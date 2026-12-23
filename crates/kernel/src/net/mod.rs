//! Сетевой стек: Ethernet, ARP, IPv4 и ICMP поверх virtio-net.
//!
//! # Что здесь есть и чего нет
//!
//! Есть ровно столько, сколько нужно, чтобы система сказала «я здесь» и
//! получила ответ: разбор кадров, таблица ARP, приём и отправка IPv4, эхо. Нет
//! ни UDP, ни TCP, ни настройки адреса по сети — это следующие фазы, и
//! появятся они службами, а не здесь.
//!
//! # Почему приём — в задаче, а не в обработчике прерывания
//!
//! Потому что кадр надо разобрать, а разбор — это чужие данные, произвольная
//! длина и решения, которые иногда заканчиваются отправкой ответа. Делать это
//! в обработчике значит держать прерывания запрещёнными столько, сколько занял
//! разбор, и отвечать на ARP из контекста, где нельзя ни подождать, ни занять
//! лок, который держит кто-то другой. Задача [`service_task`] опрашивает
//! очередь несколько сотен раз в секунду и работает на общих правах — её можно
//! вытеснить, и от этого ничего не сломается.
//!
//! # Одно состояние под одним локом
//!
//! Карта, адрес, таблица ARP и счётчики лежат в одной структуре под одним
//! [`SpinLock`]. Раздельные локи выглядели бы аккуратнее ровно до первого
//! входящего кадра, на который надо ответить: обработка держала бы лок
//! состояния и брала бы лок устройства, а отправка из оболочки — наоборот.
//! Один лок делает такой порядок невозможным по построению; критические секции
//! здесь короткие, и единственное, что делается под ним долго, — это ожидание
//! свободного дескриптора в передающей очереди.

pub mod adapter;
pub mod alx;
pub mod arp;
pub mod ath12k;
pub mod ath9k;
pub mod atl1c;
pub mod card;
pub mod dns;
pub mod e1000;
pub mod igc;
pub mod intel_gbe;
pub mod ldhost;
pub mod iwlwifi;
pub mod sky2;
pub mod atlantic;
pub mod r8169;
pub mod eth;
// 23.12: the filter of incoming connections («Сетевой фильтр»).
pub mod filter;
pub mod icmp;
pub mod ipv4;
pub mod lan;
pub mod persist;
pub mod socket;
pub mod stream;
pub mod tcp;
pub mod tg3;
pub mod udp;

use core::sync::atomic::{AtomicBool, Ordering};

use crate::sched::TaskId;
use crate::sync::SpinLock;
use crate::virtio::net::VirtioNet;
use crate::virtio::VirtioError;
use card::{Card, CardError, FRAME_MAX, Stats};
use eth::Mac;
use ipv4::Ipv4;

/// Сколько миллисекунд задача-приёмник спит между обходами очереди.
///
/// Пять — это компромисс, который видно на глаз: столько же добавляется к
/// времени отклика `ping`, и столько же ядро не тратит на пустые обходы. При
/// шестнадцати приёмных буферах этого хватает, чтобы не терять кадры на
/// эмулируемой карте; настоящее железо потребует прерываний, и это честно
/// названо в дорожной карте, а не спрятано.
const POLL_INTERVAL_MS: u64 = 5;

/// Ярлык источника прерывания для планировщика.
///
/// Число ничего не значит снаружи: `sched::Wait::Irq` источники различает, а не
/// адресует. Важно лишь, что обработчик и задача договорились об одном и том же
/// и что оно не совпадает с ярлыками xHCI (1) и питания (2).
const IRQ_SOURCE: u32 = crate::irq::source::NET;

/// Как часто крутить таймеры TCP, когда кадры приходят прерыванием.
///
/// Повторная передача и закрытие соединений идут по времени, а не по событиям:
/// молчащая сеть не разбудит никого, а таймеры крутиться обязаны. Двадцать
/// миллисекунд вместо пяти — вчетверо меньше пробуждений на молчащей машине,
/// и всё ещё вчетверо чаще самого короткого срока TCP.
const TCP_TICK_MS: u64 = 20;

/// Пришёл ли кадр с тех пор, как задача в последний раз забирала очередь.
///
/// Признак, а не счётчик: задача забирает **все** накопившиеся кадры за один
/// проход, и три прерывания подряд означают ровно то же, что одно, — «сходи
/// посмотри».
static FRAME_PENDING: AtomicBool = AtomicBool::new(false);

/// Обработчик прерывания сетевой карты.
///
/// Делает ровно две вещи: поднимает признак и будит задачу. Подтверждать
/// нечего — MSI-X доставляется сообщением, а не линией, и гасить у устройства
/// нечего (регистр ISR у virtio читают только при INTx). Разбор очереди
/// остаётся задаче: он берёт замок и разбирает кадры, а это сотни микросекунд
/// с запрещёнными прерываниями — та самая болезнь, от которой прерывания и
/// лечат.
pub fn on_interrupt() {
    FRAME_PENDING.store(true, Ordering::Release);
    crate::sched::wake_irq(IRQ_SOURCE);
}

/// Идентификатор, которым система подписывает свои эхо-запросы.
///
/// Постоянный, а не случайный: случайности в ядре пока взять негде (её
/// источник появится вместе с ключом хоста SSH), а различать надо не наши
/// запросы между собой, а наши от чужих.
const ECHO_ID: u16 = 0x4F53; // 'OS'

/// Почему не вышло.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetError {
    /// Сетевой карты в системе нет.
    NoDevice,
    /// Адрес не настроен: отправлять не от чьего имени.
    NoAddress,
    /// Адрес не в нашей сети, а шлюза нет.
    NoRoute,
    /// Аппаратный адрес получателя ещё неизвестен, запрос ARP отправлен.
    Pending,
    /// Ответа не дождались.
    Timeout,
    /// Устройство отказалось отправлять.
    Device(CardError),
    /// Не получилось с сокетом.
    Socket(socket::SocketError),
    /// Не получилось с соединением.
    Stream(stream::StreamError),
    /// Имя не годится: пустое, слишком длинное или с пустой меткой.
    BadName,
    /// Сервер имён ответил, и ответ — «такого имени нет».
    ///
    /// Отдельно от [`NetError::Timeout`] намеренно: молчание сервера означает
    /// «спросите ещё раз», а этот ответ — «перестаньте спрашивать». Слить их в
    /// одно значило бы превратить опечатку в имени в загадочную неисправность
    /// сети.
    NoSuchName,
}

impl core::fmt::Display for NetError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoDevice => f.write_str("no network card"),
            Self::NoAddress => f.write_str("no address configured, use: ip <addr>/<bits> [gateway]"),
            Self::NoRoute => f.write_str("the address is outside our network and there is no gateway"),
            Self::Pending => f.write_str("the hardware address is not known yet"),
            Self::Timeout => f.write_str("no answer"),
            Self::Device(err) => write!(f, "the card refused the frame: {err}"),
            Self::Socket(err) => write!(f, "{err}"),
            Self::Stream(err) => write!(f, "{err}"),
            Self::BadName => f.write_str("that name cannot be asked about"),
            Self::NoSuchName => f.write_str("the name server says there is no such name"),
        }
    }
}

/// Счётчики стека — то, что нельзя посмотреть у карты.
#[derive(Debug, Clone, Copy, Default)]
pub struct Counters {
    pub arp_requests_in: u64,
    pub arp_replies_in: u64,
    pub arp_requests_out: u64,
    pub arp_replies_out: u64,
    pub ipv4_in: u64,
    /// Кадры, разобрать которые не удалось или которые адресованы не нам.
    pub ignored: u64,
    pub echo_requests_in: u64,
    pub echo_replies_out: u64,
    pub echo_requests_out: u64,
    pub echo_replies_in: u64,
    pub udp_in: u64,
    pub udp_out: u64,
    /// Датаграммы, пришедшие на порт, который никто не слушает.
    pub udp_no_listener: u64,
    pub tcp_in: u64,
    pub tcp_out: u64,
    /// Сегменты, отправленные повторно, — мера того, сколько теряется.
    pub tcp_retransmits: u64,
    /// Соединения, оборванные молчанием собеседника.
    pub tcp_timeouts: u64,
    pub tcp_resets: u64,
    /// Запросы DHCP, ушедшие на порт 67, и ответы сервера (с 67 на 68) —
    /// 11.12, «Диагностика»: по ним видно, молчит сервер или карта не
    /// принимает вовсе.
    pub dhcp_out: u64,
    pub dhcp_in: u64,
}

/// Пришедший эхо-ответ: кто ответил и когда.
#[derive(Clone, Copy)]
struct Reply {
    from: Ipv4,
    id: u16,
    sequence: u16,
    at_ms: u64,
}

/// Всё состояние сети.
struct Interface {
    /// Карта — за договором, а не за именем типа: в системе их теперь больше
    /// одной, и стек не должен знать, с какой он работает (см. [`card`]).
    device: alloc::boxed::Box<dyn Card>,
    mac: Mac,
    address: Ipv4,
    netmask: Ipv4,
    gateway: Ipv4,
    table: arp::Table,
    sockets: socket::Table,
    streams: stream::Streams,
    counters: Counters,
    /// Адрес сервера имён — от DHCP или заданный руками.
    dns: Ipv4,
    /// Последний пришедший эхо-ответ. Одно место, а не очередь: `ping` в
    /// системе один и спрашивает про конкретный номер.
    last_reply: Option<Reply>,
    /// Счётчик исходящих пакетов IPv4 — он же их идентификатор.
    next_id: u16,
    /// Петля: кадры для `127.0.0.0/8` и для своего же адреса. Карте они не
    /// отдаются — их разбирает сетевая задача, как принятые (см.
    /// [`send_ipv4`]). Так устроено `lo` у Linux, и на этом держатся
    /// программы, говорящие сами с собой по TCP: интерфейс Rider и его
    /// движок .NET.
    looped: alloc::collections::VecDeque<alloc::vec::Vec<u8>>,
    /// Пачка кадров с карты разбирается — чистые подтверждения копятся и
    /// уходят одним на соединение после пачки (10.11, Wi-Fi телефона: кадр
    /// там уходит медленно, и подтверждение на каждый сегмент ограничивало
    /// приём ~280 сегментами в секунду, 350 КиБ/с).
    defer_acks: bool,
    /// Per-adapter settings of «Сетевые подключения» (25.11, see [`adapter`]):
    /// switched on, address by DHCP or by hand, DNS by hand, the alternate
    /// DNS server, the last lease and since when the address is there.
    cfg: adapter::State,
}

/// «Карта» машины без сети: только петля (`lo`). Наружу ничего не уходит и
/// ничего не приходит; картой для трея и DHCP она не считается ([`PRESENT`]
/// не поднимается).
struct Loopback;

/// Имя, по которому петлю узнают: настоящая карта, пришедшая позже, её
/// заменяет (см. [`attach_usb`]).
const LOOPBACK_NAME: &str = "loopback";

impl Card for Loopback {
    fn name(&self) -> &'static str {
        LOOPBACK_NAME
    }
    fn mac(&self) -> [u8; 6] {
        [0; 6]
    }
    fn send(&mut self, _frame: &[u8]) -> Result<(), CardError> {
        Ok(())
    }
    fn receive(&mut self, _frame: &mut [u8; FRAME_MAX]) -> Option<usize> {
        None
    }
    fn stats(&self) -> Stats {
        Stats::default()
    }
    // Кадры петли будят задачу тем же путём, что прерывание карты, — и
    // молчащая машина без сети не просыпается двести раз в секунду ради опроса.
    fn interrupts(&self) -> bool {
        true
    }
}

static INTERFACE: SpinLock<Option<Interface>> = SpinLock::new(None);

/// Карта есть — без замка.
///
/// Флаг, а не вопрос к [`INTERFACE`]: [`is_present`] зовут из-под замка стола
/// на каждую клавишу в «Параметрах» (фаза С6), а сетевая задача под замком
/// интерфейса печатает в окно — то есть просит замок стола. Два замка в
/// обратном порядке однажды встретились, и машина встала на тринадцатом
/// Backspace. Атомик замка не берёт, и встречаться нечему.
static PRESENT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// Адрес назначен — тоже без замка, для значка сети в трее: тот спрашивает
/// на каждое событие ввода, и замок сети под это не годится.
static HAS_ADDRESS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Есть ли у машины адрес — без замка.
pub fn has_address() -> bool {
    HAS_ADDRESS.load(core::sync::atomic::Ordering::Acquire)
}

/// The interface's card is Wi-Fi (03.12) — without the lock, for the tray:
/// a wired card with its cable keeps the wired icon even with Wi-Fi joined.
static WIRELESS: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Does Wi-Fi carry the interface now.
pub fn on_wifi() -> bool {
    WIRELESS.load(core::sync::atomic::Ordering::Acquire)
}

/// Найти сетевую карту и поднять её.
///
/// # Safety
///
/// Ядро должно исполняться на собственных таблицах страниц, а `rsdp` — быть
/// адресом таблиц ACPI из хэндоффа (ноль означает «таблиц нет»).
pub unsafe fn init(rsdp: u64) {
    crate::kprintln!();
    crate::kprintln!("---- network ----------------------------------------------------");
    // SAFETY: контракт функции.
    unsafe { probe(rsdp) };
    // Qualcomm WCN7850 Wi-Fi (03.12): found here, started when its firmware
    // package is there (see `ath12k`).
    // SAFETY: контракт функции.
    unsafe { ath12k::note_at_boot(rsdp) };
    // Intel Wi-Fi: found here, booted by its task when the firmware package is on the disk.
    // SAFETY: контракт функции.
    unsafe { iwlwifi::note_at_boot(rsdp) };
    // Wi-Fi cards (03.12) — after the wired card: both may be there, the
    // stack picks by priority (`attach_wifi`).
    // SAFETY: контракт функции.
    unsafe { crate::wifi::pc::probe(rsdp) };
    INITIALIZED.store(true, core::sync::atomic::Ordering::Release);
    // Карты на шине PCI нет, а сеть по USB (фаза 68p) могла подняться раньше —
    // USB заводится до сети.
    if !is_present() {
        let pending = PENDING_USB.lock().take();
        if let Some(card) = pending {
            crate::kprintln!("  network     : no PCI card we drive; using the USB network adapter");
            start(card);
        }
    }
    if !is_present() {
        start_loopback();
    }
}

/// Сеть без карты: одна петля, `127.0.0.1/8`, как `lo` у Linux.
///
/// Без неё на машине без сети не открывался ни один сокет (`Network is
/// down`), а программы, говорящие сами с собой по TCP, этого не переживают:
/// интерфейс Rider связан со своим движком .NET соединением на `127.0.0.1`.
fn start_loopback() {
    *INTERFACE.lock() = Some(Interface {
        device: alloc::boxed::Box::new(Loopback),
        mac: [0; 6],
        address: Ipv4::LOOPBACK,
        netmask: Ipv4::from_bytes([255, 0, 0, 0]),
        gateway: Ipv4::UNSPECIFIED,
        table: arp::Table::new(),
        sockets: socket::Table::new(),
        streams: stream::Streams::new(),
        counters: Counters::default(),
        dns: Ipv4::UNSPECIFIED,
        last_reply: None,
        next_id: 1,
        looped: alloc::collections::VecDeque::new(),
        defer_acks: false,
        cfg: adapter::State::new(),
    });
    match crate::sched::spawn_daemon("net", service_task) {
        Ok(id) => crate::kprintln!("  network     : no card; loopback 127.0.0.1/8 only, task {id}"),
        Err(err) => crate::kprintln!("  network     : the loopback task did not start: {err}"),
    }
}

/// Найти карту на шине PCI и поднять её.
///
/// # Safety
///
/// См. [`init`].
unsafe fn probe(rsdp: u64) {
    if rsdp == 0 && !crate::pci::has_tree_host() {
        crate::kprintln!(
            "  network     : no ACPI tables and no PCIe in the device tree: no network on this machine"
        );
        return;
    }

    // SAFETY: контракт функции.
    let root = match unsafe { crate::pci::Root::discover(rsdp) } {
        Ok(root) => root,
        Err(err) => {
            crate::kprintln!("  network     : no PCI at all ({err}): no network");
            return;
        }
    };

    // Семейства перебираются по очереди — от виртуальной карты к настоящим.
    // Порядок тот же, что у вероятности встречи: virtio-net опознаётся парой
    // идентификаторов и стоит в каждой второй виртуальной машине, e1000 — в
    // несчётном множестве настоящих и в QEMU.
    //
    // SAFETY: см. выше.
    let virtio = unsafe { VirtioNet::probe(&root) };
    // The harness's virtual Wi-Fi air (03.12): a virtio card with the MAC
    // prefix 02:57:41 carries 802.11 frames, it is a radio, not a LAN card.
    let virtio = match virtio {
        Ok(card) if crate::wifi::hwsim::is_air(&card) => {
            crate::kprintln!("  network     : virtio-net {} is the harness's virtual Wi-Fi air", eth::Display(card.mac()));
            crate::wifi::pc::register(alloc::boxed::Box::new(crate::wifi::hwsim::Hwsim::new(alloc::boxed::Box::new(card))));
            Err(VirtioError::NoCapabilities)
        }
        other => other,
    };
    let device: alloc::boxed::Box<dyn Card> = match virtio {
        Ok(card) => alloc::boxed::Box::new(card),
        // Карты virtio нет — это обычное состояние настоящей машины, а не
        // поломка: спрашиваем следующее семейство.
        //
        // SAFETY: см. выше.
        Err(VirtioError::NoCapabilities) => match unsafe { e1000::E1000::probe(&root) } {
            Ok(card) => {
                crate::devices::claim(card.address(), "e1000");
                if !card.link_up() {
                    // Провод не воткнут — самая частая причина молчащей сети.
                    // Сказать это здесь дешевле, чем выяснять через минуту по
                    // молчанию DHCP.
                    crate::kprintln!(
                        "  network     : e1000 8086:{:04x}: no link on the wire yet",
                        card.device_id()
                    );
                }
                alloc::boxed::Box::new(card)
            }
            // Карты Intel нет — спрашиваем Atheros. Порядок между ними
            // безразличен: обе опознаются обходом шины, и в одной машине их не
            // бывает двух.
            //
            // SAFETY: см. выше.
            // Intel e1000e/igb (03.12): the I219 on board of most Intel
            // machines, I211/I210/I350 on many others, the 82574L and 82576 of
            // QEMU. Asked only when such a card is on the bus.
            //
            // SAFETY: see above.
            Err(e1000::E1000Error::NoCard) if unsafe { intel_gbe::present(&root) } => {
                // SAFETY: see above.
                match unsafe { intel_gbe::IntelGbe::probe(&root) } {
                    Ok(card) => {
                        crate::devices::claim(card.address(), card.driver_name());
                        if !card.link_up() {
                            crate::kprintln!(
                                "  network     : {} 8086:{:04x}: no link on the wire yet",
                                card.driver_name(),
                                card.device_id()
                            );
                        }
                        alloc::boxed::Box::new(card)
                    }
                    Err(err) => {
                        crate::kprintln!("  network     : the Intel card did not come up: {err}");
                        return;
                    }
                }
            }
            Err(e1000::E1000Error::NoCard) => match unsafe { atl1c::Atl1c::probe(&root) } {
                Ok(card) => {
                    crate::devices::claim(card.address(), "atl1c");
                    if !card.link_up() {
                        crate::kprintln!(
                            "  network     : atl1c 1969:{:04x}: no link on the wire yet",
                            card.device_id()
                        );
                    }
                    alloc::boxed::Box::new(card)
                }
                // Atheros тоже нет — спрашиваем Realtek: одно семейство r8169
                // (30.11) — RTL8125 2.5G (15.11: встроенная сеть плат на AM5),
                // RTL8168/8111, RTL8101/8105/8106, RTL8126, RTL8169.
                //
                // SAFETY: см. выше.
                Err(atl1c::Atl1cError::NoCard) => match unsafe { r8169::R8169::probe(&root) } {
                    Ok(card) => {
                        crate::devices::claim(card.address(), card.driver_name());
                        if !card.link_up() {
                            crate::kprintln!(
                                "  network     : {} {:04x}:{:04x}: no link on the wire yet",
                                card.driver_name(),
                                card.vendor_id(),
                                card.device_id()
                            );
                        }
                        alloc::boxed::Box::new(card)
                    }
                    // Intel I225/I226 2.5G (igc) and Qualcomm Atheros/Killer
                    // AR816x/AR817x/E2x00 (alx), 03.12: asked last, so a board
                    // with a second, older port keeps it if these fail.
                    //
                    // SAFETY: see above.
                    Err(r8169::R8169Error::NoCard) if unsafe { igc::present(&root) || alx::present(&root) } => {
                        // SAFETY: see above.
                        match unsafe { probe_igc_alx(&root) } {
                            Some(card) => card,
                            None => return,
                        }
                    }
                    Err(r8169::R8169Error::NoCard) => {
                    // Broadcom tg3, Marvell sky2, Aquantia atlantic (03.12):
                    // asked only when such a card is on the bus; one that
                    // did not come up has said why already.
                    //
                    // SAFETY: see above.
                    if unsafe { more_present(&root) } {
                        // SAFETY: see above.
                        if let Some(card) = unsafe { probe_more(&root) } {
                            start(card);
                        }
                        return;
                    }
                    // Ни одной карты, которую мы умеем. Машина без сети — это
                    // законное состояние, а вот машина с картой, к которой нет
                    // драйвера, — повод назвать её идентификаторы вслух: по ним
                    // пишется драйвер, а по словам «сеть не работает» — ничего.
                    //
                    // SAFETY: см. выше.
                    // Cards some driver took (the harness's Wi-Fi air,
                    // 03.12) are driven, not «without a driver».
                    let others: alloc::vec::Vec<_> = unsafe { e1000::undriven(&root) }
                        .into_iter()
                        .filter(|(at, _, _)| crate::devices::claimed_by(*at).is_none())
                        .collect();
                    if others.is_empty() {
                        crate::kprintln!("  network     : no network card attached to this machine");
                    } else {
                        for (at, vendor, model) in others {
                            crate::kprintln!(
                                "  network     : {at} {vendor:04x}:{model:04x} is a network card, and this kernel has no driver for it"
                            );
                        }
                        crate::kprintln!(
                            "  network     : drivers in this kernel: virtio-net, e1000, Intel e1000e/igb (82574, 82579, I217/I218/I219, 82576, I350, I210/I211), Intel igc (I225/I226), Atheros atl1c (AR8131/8132/8151/8152), Qualcomm Atheros/Killer alx (AR8161/8162/8171/8172, E2200/E2400/E2500), Realtek r8169 (RTL8101/8168/8125/8126), Broadcom tg3 (BCM5705-5762, 5717-5720), Marvell sky2 (Yukon-2), Aquantia atlantic (AQC107-AQC116), and USB RNDIS/CDC ECM"
                        );
                    }
                    return;
                }
                    Err(err) => {
                        crate::kprintln!("  network     : the Realtek card did not come up: {err}");
                        return;
                    }
                },
                Err(err) => {
                    crate::kprintln!("  network     : the card did not come up: {err}");
                    return;
                }
            },
            Err(err) => {
                crate::kprintln!("  network     : the card did not come up: {err}");
                return;
            }
        },
        Err(err) => {
            crate::kprintln!("  network     : the card did not come up: {err}");
            return;
        }
    };

    start(device);
}

/// Intel I225/I226 (igc), else Qualcomm Atheros/Killer (alx); `None` — the
/// card did not come up (the reason is in the log).
///
/// # Safety
///
/// As [`probe`].
unsafe fn probe_igc_alx(root: &crate::pci::Root) -> Option<alloc::boxed::Box<dyn Card>> {
    // SAFETY: contract of the function.
    if unsafe { igc::present(root) } {
        // SAFETY: see above.
        match unsafe { igc::Igc::probe(root) } {
            Ok(card) => {
                crate::devices::claim(card.address(), "igc");
                if !card.link_up() {
                    crate::kprintln!("  network     : igc 8086:{:04x}: no link on the wire yet", card.device_id());
                }
                return Some(alloc::boxed::Box::new(card));
            }
            Err(err) => crate::kprintln!("  network     : the Intel I225/I226 card did not come up: {err}"),
        }
    }
    // SAFETY: see above.
    if unsafe { alx::present(root) } {
        // SAFETY: see above.
        match unsafe { alx::Alx::probe(root) } {
            Ok(card) => {
                crate::devices::claim(card.address(), "alx");
                if !card.link_up() {
                    crate::kprintln!("  network     : alx 1969:{:04x}: no link on the wire yet", card.device_id());
                }
                return Some(alloc::boxed::Box::new(card));
            }
            Err(err) => crate::kprintln!("  network     : the Atheros/Killer card did not come up: {err}"),
        }
    }
    None
}

/// A driven Broadcom tg3, Marvell sky2 or Aquantia atlantic card is on the
/// bus (03.12).
///
/// # Safety
///
/// As [`crate::pci::for_each`].
unsafe fn more_present(root: &crate::pci::Root) -> bool {
    let mut found = false;
    // SAFETY: contract of the function.
    unsafe {
        crate::pci::for_each(root, |device| {
            let (vendor, model) = (device.vendor, device.device);
            found = bcm_nic::ids::supports(vendor, model)
                || yukon_nic::ids::supports(vendor, model)
                || aq_nic::ids::supports(vendor, model);
            !found
        });
    }
    found
}

/// Start the first of them that comes up (each driver claims its card and
/// says why it did not).
///
/// # Safety
///
/// As [`probe`].
unsafe fn probe_more(root: &crate::pci::Root) -> Option<alloc::boxed::Box<dyn Card>> {
    // SAFETY: contract of the function.
    unsafe { tg3::probe_card(root) }
        // SAFETY: as above.
        .or_else(|| unsafe { sky2::probe_card(root) })
        // SAFETY: as above.
        .or_else(|| unsafe { atlantic::probe_card(root) })
}

/// Подключить карту к стеку и завести задачу-приёмник.
fn start(device: alloc::boxed::Box<dyn Card>) {
    INITIALIZED.store(true, core::sync::atomic::Ordering::Release);
    let mac = device.mac();
    crate::kprintln!("  network     : {}, hardware address {}", device.name(), eth::Display(mac));

    PRESENT.store(true, core::sync::atomic::Ordering::Release);
    WIRELESS.store(device.wireless(), core::sync::atomic::Ordering::Release);
    *INTERFACE.lock() = Some(Interface {
        device,
        mac,
        address: Ipv4::UNSPECIFIED,
        netmask: Ipv4::UNSPECIFIED,
        gateway: Ipv4::UNSPECIFIED,
        table: arp::Table::new(),
        sockets: socket::Table::new(),
        streams: stream::Streams::new(),
        counters: Counters::default(),
        dns: Ipv4::UNSPECIFIED,
        last_reply: None,
        next_id: 1,
        looped: alloc::collections::VecDeque::new(),
        defer_acks: false,
        cfg: adapter::State::new(),
    });

    // Задача-приёмник заводится сразу и служебной: она работает, пока работает
    // система, но сама по себе поводом ей работать не является — иначе `exit` в
    // оболочке перестал бы останавливать машину.
    // Как задача будет ждать кадры — часть того, что о системе надо знать, а
    // не подробность драйвера: «сеть на прерываниях» и «сеть на опросе»
    // различаются задержкой ввода и тем, спит ли процессор вообще. Строка
    // говорит, что вышло на **этой** машине, а не что задумывалось.
    let by_interrupt = INTERFACE
        .lock()
        .as_ref()
        .is_some_and(|iface| iface.device.interrupts());
    match crate::sched::spawn_daemon("net", service_task) {
        Ok(id) if by_interrupt => crate::kprintln!(
            "  network     : receive task {id}, woken by interrupt (TCP timers every {TCP_TICK_MS} ms)"
        ),
        Ok(id) => crate::kprintln!(
            "  network     : receive task {id}, polling every {POLL_INTERVAL_MS} ms"
        ),
        Err(err) => crate::kprintln!("  network     : the receive task did not start: {err}"),
    }
    crate::kprintln!("  network     : no address yet; set one with `ip <addr>/<bits> [gateway]`");
}

/// Сетевой стек уже прошёл выбор карты (`init`): USB-карта, пришедшая
/// позже, подключается сразу, а не ждёт его.
static INITIALIZED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// USB-карта, поднятая до выбора карты (фаза 68p).
static PENDING_USB: SpinLock<Option<alloc::boxed::Box<dyn Card>>> = SpinLock::new(None);

/// Принять сетевую функцию USB (фаза 68p).
///
/// До выбора карты она ждёт его (карта на шине PCI, если есть, главнее). После
/// — подключается, если карты нет или прежняя тоже была USB (телефон
/// переподключили); настоящая карта на шине USB-картой не подменяется.
pub fn attach_usb(card: alloc::boxed::Box<dyn Card>) {
    if !INITIALIZED.load(core::sync::atomic::Ordering::Acquire) {
        *PENDING_USB.lock() = Some(card);
        return;
    }
    let mut interface = INTERFACE.lock();
    match interface.as_mut() {
        // Была одна петля — карта занимает её место; петля остаётся в
        // `send_ipv4` и без собственного интерфейса.
        Some(iface) if iface.device.name() == LOOPBACK_NAME => {
            crate::kprintln!("  network     : {}, hardware address {}", card.name(), eth::Display(card.mac()));
            iface.mac = card.mac();
            iface.device = card;
            iface.address = Ipv4::UNSPECIFIED;
            iface.netmask = Ipv4::UNSPECIFIED;
            PRESENT.store(true, core::sync::atomic::Ordering::Release);
        }
        // A restarted driver host (11.12) takes the place of its own dead interface.
        Some(iface) if iface.device.name().starts_with("usb-") || iface.device.name().ends_with("(linux)") => {
            crate::kprintln!(
                "  network     : {} replaces the previous USB adapter, hardware address {}",
                card.name(),
                eth::Display(card.mac())
            );
            iface.mac = card.mac();
            iface.device = card;
        }
        Some(iface) => {
            crate::kprintln!(
                "  network     : {} stays; the USB adapter is not used",
                iface.device.name()
            );
        }
        None => {
            drop(interface);
            start(card);
        }
    }
}

/// The card kept aside by priority (03.12): the wired card while Wi-Fi
/// carries the traffic (cable out), or Wi-Fi while the cable is in. The
/// stack still holds one interface (TODO: several at once); this is the
/// Windows rule «cable first» on top of it.
static STANDBY: SpinLock<Option<alloc::boxed::Box<dyn Card>>> = SpinLock::new(None);

/// A wired card that says its cable is out.
fn wired_down(card: &dyn Card) -> bool {
    !card.wireless() && card.name() != LOOPBACK_NAME && card.link().is_some_and(|(up, _)| !up)
}

/// Put `card` in place of the interface's card: a new network — no address,
/// an empty ARP table, the adapter settings of the new card. Returns the old
/// card.
fn replace_card(iface: &mut Interface, card: alloc::boxed::Box<dyn Card>) -> alloc::boxed::Box<dyn Card> {
    crate::kprintln!("  network     : {}, hardware address {}", card.name(), eth::Display(card.mac()));
    iface.mac = card.mac();
    WIRELESS.store(card.wireless(), core::sync::atomic::Ordering::Release);
    let old = core::mem::replace(&mut iface.device, card);
    iface.address = Ipv4::UNSPECIFIED;
    iface.netmask = Ipv4::UNSPECIFIED;
    iface.gateway = Ipv4::UNSPECIFIED;
    iface.table = arp::Table::new();
    iface.cfg = adapter::State::new();
    HAS_ADDRESS.store(false, core::sync::atomic::Ordering::Release);
    PRESENT.store(true, core::sync::atomic::Ordering::Release);
    old
}

/// After a card change: the new card's settings, and a fresh lease now.
fn after_card_change() {
    adapter::adopt();
    adapter::renew_now();
}

/// Принять Wi-Fi (телефон 04.11, ПК 03.12): занимает место петли или
/// прежней USB-карты; адрес — заново, его спросит `/bin/dhcp`. Проводная
/// карта с кабелем главнее (как в Windows): тогда Wi-Fi ждёт в запасе и
/// заменит её, когда кабель вынут.
pub fn attach_wifi(card: alloc::boxed::Box<dyn Card>) {
    let mut interface = INTERFACE.lock();
    match interface.as_mut() {
        Some(iface) if iface.device.name() == LOOPBACK_NAME || iface.device.name().starts_with("usb-") || iface.device.wireless() => {
            let _ = replace_card(iface, card);
        }
        Some(iface) if wired_down(&*iface.device) => {
            crate::kprintln!("  network     : {} has no cable; Wi-Fi takes over, the wired card waits", iface.device.name());
            let old = replace_card(iface, card);
            *STANDBY.lock() = Some(old);
        }
        Some(iface) => {
            crate::kprintln!("  network     : {} stays (cable first); Wi-Fi waits until the cable is out", iface.device.name());
            *STANDBY.lock() = Some(card);
            return;
        }
        None => {
            drop(interface);
            start(card);
            after_card_change();
            return;
        }
    }
    drop(interface);
    after_card_change();
}

/// Wi-Fi lost its network (03.12): back to the wired card if one waits;
/// otherwise the Wi-Fi card stays without an address until it joins again.
pub fn detach_wifi() {
    let mut interface = INTERFACE.lock();
    let mut standby = STANDBY.lock();
    if standby.as_ref().is_some_and(|card| card.wireless()) {
        *standby = None;
        return;
    }
    let Some(iface) = interface.as_mut() else { return };
    if !iface.device.wireless() {
        return;
    }
    match standby.take() {
        Some(wired) => {
            crate::kprintln!("  network     : Wi-Fi is gone; back to {}", wired.name());
            let _ = replace_card(iface, wired);
        }
        None => {
            iface.address = Ipv4::UNSPECIFIED;
            iface.netmask = Ipv4::UNSPECIFIED;
            iface.gateway = Ipv4::UNSPECIFIED;
            iface.table = arp::Table::new();
            HAS_ADDRESS.store(false, core::sync::atomic::Ordering::Release);
            return;
        }
    }
    drop(standby);
    drop(interface);
    after_card_change();
}

/// The cable came back or went away (03.12): swap the waiting card in when
/// the rule «cable first, else Wi-Fi» says so. Called by the network task
/// about once a second.
fn priority_check() {
    let swapped = {
        let mut interface = INTERFACE.lock();
        let mut standby = STANDBY.lock();
        let (Some(iface), Some(waiting)) = (interface.as_mut(), standby.as_ref()) else { return };
        let swap = if iface.device.wireless() {
            // The cable is back: a wired card whose link is up (or unknown).
            !waiting.wireless() && waiting.link().is_none_or(|(up, _)| up)
        } else {
            waiting.wireless() && wired_down(&*iface.device) && waiting.link().is_some_and(|(up, _)| up)
        };
        if swap {
            let card = standby.take();
            if let Some(card) = card {
                crate::kprintln!("  network     : switching from {} to {} (cable first, else Wi-Fi)", iface.device.name(), card.name());
                let old = replace_card(iface, card);
                *standby = Some(old);
            }
        }
        swap
    };
    if swapped {
        after_card_change();
    }
}

/// The link of the card in use as last seen: 0 — not known, 1 — down, 2 — up.
static LINK_SEEN: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// The cable of the card in use (04.12, Roman: «выключен, потом включаю —
/// адрес не назначается»; 13.12, ThinkPad P52: booted without the cable,
/// plugged in later - no address ever). As Windows: the cable out - an
/// address that came by DHCP is released (`ip`, `netcfg` and «Параметры» do
/// not show the address of a network that is gone); the cable in - the
/// address is asked for at once. Also when frames were dropped for lack of a
/// link ([`card::take_no_link`]) and the link is up now: `/bin/dhcp` may be
/// sleeping 10 s after a round whose frames never left. Common to every
/// wired card that reports its link (`Card::link`: e1000, e1000e/igb,
/// virtio-net with VIRTIO_NET_F_STATUS, Realtek, ...). Called by the network
/// task about once a second.
fn link_watch() {
    use core::sync::atomic::Ordering;
    let renew = {
        let mut guard = INTERFACE.lock();
        let Some(iface) = guard.as_mut() else { return };
        if iface.device.name() == LOOPBACK_NAME || iface.device.wireless() {
            LINK_SEEN.store(0, Ordering::Relaxed);
            return;
        }
        let Some((up, _)) = iface.device.link() else { return };
        let before = LINK_SEEN.swap(if up { 2 } else { 1 }, Ordering::Relaxed);
        let name = iface.device.name();
        let on_dhcp = iface.cfg.enabled && iface.cfg.dhcp;
        if before == 2 && !up {
            crate::kprintln!("  network     : {name}: cable out");
            if on_dhcp && !iface.address.is_unspecified() {
                crate::kprintln!("  network     : {name}: address {} released (no cable)", iface.address);
                forget_address(iface);
            }
        }
        let starved = up && card::take_no_link();
        if before == 1 && up && on_dhcp {
            crate::kprintln!("  network     : {name}: cable in, asking for an address");
            forget_address(iface);
            true
        } else if starved && on_dhcp && iface.address.is_unspecified() {
            crate::kprintln!("  network     : {name}: link up, asking for an address now");
            true
        } else {
            false
        }
    };
    if renew {
        adapter::renew_now();
    }
}

/// The interface without an address: the network it was on may be gone.
fn forget_address(iface: &mut Interface) {
    iface.address = Ipv4::UNSPECIFIED;
    iface.netmask = Ipv4::UNSPECIFIED;
    iface.gateway = Ipv4::UNSPECIFIED;
    iface.table = arp::Table::new();
    iface.cfg.lease = None;
    HAS_ADDRESS.store(false, core::sync::atomic::Ordering::Release);
}

/// When the priority was last looked at.
static PRIORITY_AT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Есть ли в системе сетевая карта.
pub fn is_present() -> bool {
    PRESENT.load(core::sync::atomic::Ordering::Acquire)
}

/// Настройка интерфейса — то, что показывает команда `ip`.
#[derive(Clone, Copy)]
pub struct Status {
    /// Имя драйвера карты: `virtio-net`, `e1000`. Спрашивается у карты, а не
    /// вписано в оболочку: зашитое имя врало бы на всякой машине, кроме той,
    /// для которой его вписали.
    pub name: &'static str,
    pub mac: Mac,
    pub address: Ipv4,
    pub netmask: Ipv4,
    pub gateway: Ipv4,
    pub dns: Ipv4,
    pub link: Stats,
    pub counters: Counters,
    /// Сколько сокетов открыто и сколько датаграмм они потеряли.
    pub sockets: (usize, u64),
    /// Сколько соединений живо и сколько из них установлено.
    pub streams: (usize, usize),
}

pub fn status() -> Option<Status> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref()?;
    // A switched-off adapter («Отключить», 25.11) has no address for anyone:
    // the tray, «Параметры» and the Linux layer see it as not connected.
    let off = !iface.cfg.enabled;
    let hide = |value: Ipv4| if off { Ipv4::UNSPECIFIED } else { value };
    Some(Status {
        name: iface.device.name(),
        mac: iface.mac,
        address: hide(iface.address),
        netmask: hide(iface.netmask),
        gateway: hide(iface.gateway),
        dns: hide(iface.dns),
        link: iface.device.stats(),
        counters: iface.counters,
        sockets: iface.sockets.stats(),
        streams: iface.streams.summary(),
    })
}

/// Открытые сокеты UDP: локальный порт и задача-владелец (`ip`, 17.12).
pub fn socket_owners() -> alloc::vec::Vec<(u16, crate::sched::TaskId)> {
    INTERFACE.lock().as_ref().map(|iface| iface.sockets.owners()).unwrap_or_default()
}

/// Интерфейс так, как его видят программы Linux (netlink, ioctl `SIOCGIF*`,
/// `/proc/net`, `/sys/class/net`) — 16.11.2026.
#[derive(Clone, Copy)]
pub struct IfInfo {
    /// Номер `ifindex`: петля — 1, карта — 2.
    pub index: u32,
    /// Имя Linux: `lo`, `eth0`. Имя драйвера наружу не отдаётся — программы
    /// Linux ждут короткие привычные имена.
    pub name: &'static str,
    pub loopback: bool,
    /// Тип `ARPHRD_*`: 1 — Ethernet, 772 — петля.
    pub hwtype: u16,
    pub mac: Mac,
    pub mtu: u32,
    /// Флаги `IFF_*` (с `IFF_RUNNING` и `IFF_LOWER_UP`, как в netlink).
    pub flags: u32,
    /// Адрес IPv4 и длина префикса; `None` — адреса ещё нет (ждём DHCP).
    pub address: Option<(Ipv4, u8)>,
    pub gateway: Ipv4,
    pub stats: Stats,
}

impl IfInfo {
    /// Есть ли связь (`IFF_RUNNING`).
    pub fn running(&self) -> bool {
        self.flags & 0x40 != 0
    }

    /// Широковещательный адрес сети интерфейса (без адреса — ноль).
    pub fn broadcast(&self) -> Ipv4 {
        match self.address {
            Some((address, prefix)) => {
                address.network_broadcast(Ipv4::from_prefix(u32::from(prefix)).unwrap_or(Ipv4::UNSPECIFIED))
            }
            None => Ipv4::UNSPECIFIED,
        }
    }
}

/// Интерфейсы для программ Linux — одним снимком: петля `lo` есть всегда, а
/// карта `eth0` — если она есть ([`is_present`]). Петлю стек отдельным
/// объектом не держит (кадры себе идут очередью `looped`), так что `lo`
/// собирается здесь; без карты в [`INTERFACE`] стоит сама петля, и второго
/// `127.0.0.1` не появляется.
///
/// Одно место на всех потребителей: номера и имена везде совпадают — glibc
/// (`getifaddrs`) бросает список и начинает заново, если адрес ссылается на
/// интерфейс, которого не было в списке интерфейсов. Сюда же добавлять вторую
/// карту, когда их станет больше одной.
pub fn interfaces() -> alloc::vec::Vec<IfInfo> {
    const IFF_UP: u32 = 0x1;
    const IFF_BROADCAST: u32 = 0x2;
    const IFF_LOOPBACK: u32 = 0x8;
    const IFF_RUNNING: u32 = 0x40;
    const IFF_MULTICAST: u32 = 0x1000;
    const IFF_LOWER_UP: u32 = 0x1_0000;
    let mut list = alloc::vec![IfInfo {
        index: 1,
        name: "lo",
        loopback: true,
        hwtype: 772,
        mac: [0; 6],
        mtu: 65_536,
        flags: IFF_UP | IFF_LOOPBACK | IFF_RUNNING | IFF_LOWER_UP,
        address: Some((Ipv4::from_bytes([127, 0, 0, 1]), 8)),
        gateway: Ipv4::UNSPECIFIED,
        stats: Stats::default(),
    }];
    if let Some(status) = status().filter(|status| is_present() && status.name != LOOPBACK_NAME) {
        let address = (!status.address.is_unspecified())
            .then(|| (status.address, status.netmask.prefix().unwrap_or(0).min(32) as u8));
        // Без адреса — поднят, но «не работает»: ни DHCP, ни ручной настройки
        // ещё не было.
        let running = if address.is_some() { IFF_RUNNING | IFF_LOWER_UP } else { 0 };
        list.push(IfInfo {
            index: 2,
            name: "eth0",
            loopback: false,
            hwtype: 1,
            mac: status.mac,
            mtu: 1500,
            flags: IFF_UP | IFF_BROADCAST | IFF_MULTICAST | running,
            address,
            gateway: status.gateway,
            stats: status.link,
        });
    }
    list
}

/// Задать адрес, маску и шлюз.
///
/// Шлюз проверяется на принадлежность нашей сети: шлюз, до которого нельзя
/// достучаться напрямую, — это опечатка, и обнаружить её лучше здесь, чем по
/// молчащему `ping` через минуту.
pub fn configure(address: Ipv4, netmask: Ipv4, gateway: Ipv4) -> Result<(), NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    if !gateway.is_unspecified() && !gateway.same_network(address, netmask) {
        return Err(NetError::NoRoute);
    }
    // «Длительность» of the adapter's status counts from a new address.
    if address != iface.address {
        iface.cfg.since_ms = crate::time::uptime_ms();
    }
    iface.address = address;
    iface.netmask = netmask;
    iface.gateway = gateway;
    HAS_ADDRESS.store(!address.is_unspecified() && iface.cfg.enabled, core::sync::atomic::Ordering::Release);
    Ok(())
}

/// Задать настройки целиком — то, что приносит клиент DHCP.
///
/// Отличается от [`configure`] только сервером имён: ноль в нём означает «не
/// менять», потому что аренда без предложенного сервера имён — обычное дело, а
/// стереть уже известный из-за этого было бы потерей.
pub fn configure_all(
    address: Ipv4,
    netmask: Ipv4,
    gateway: Ipv4,
    dns: Ipv4,
) -> Result<(), NetError> {
    let before = status().map(|s| (s.address, s.netmask, s.gateway));
    configure(address, netmask, gateway)?;
    // В журнал ядра: на телефоне адрес от DHCP видно только по кабелю. A
    // renewal with the same address changes nothing (connections, ARP stay)
    // and says so (25.11, hw-log19: five identical lines looked like resets).
    if before == Some((address, netmask, gateway)) {
        crate::kprintln!("  network     : lease renewed, address {address} unchanged");
    } else {
        crate::kprintln!("  network     : address {address}, gateway {gateway}, dns {dns}");
    }
    if !dns.is_unspecified() {
        let mut guard = INTERFACE.lock();
        let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
        // DNS servers set by hand (25.11) outlive any lease.
        if !iface.cfg.dns_manual {
            iface.dns = dns;
        }
    }
    if !DIAG_STARTED.swap(true, core::sync::atomic::Ordering::AcqRel) {
        let _ = crate::sched::spawn_daemon("net-diag", diag_task);
    }
    Ok(())
}

/// Retransmissions already told to the log (the first 20 of a boot).
static RETRANSMITS_TOLD: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

static DIAG_STARTED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Самопроверка сети в журнал после первого адреса (17.11, ПК Романа:
/// адрес по DHCP есть, а ни страниц, ни пинга с соседнего ПК — журнал о сети
/// молчал). Пинг шлюза, имя через DNS, затем счётчики карты и стека раз в
/// минуту первые десять минут: по ним видно, где рвётся — приём, ARP, DNS.
fn diag_task() {
    crate::sched::sleep_ms(3000);
    let line = |what: &str| {
        if let Some(s) = status() {
            crate::kprintln!(
                "  net-diag    : {what}: rx {} frames ({} dropped), tx {} ({} dropped); arp req in {} out {}, replies in {} out {}; ipv4 in {}, ignored {}; udp in {} out {} (no listener {}); tcp in {} out {} retrans {}",
                s.link.rx_frames, s.link.rx_dropped, s.link.tx_frames, s.link.tx_dropped,
                s.counters.arp_requests_in, s.counters.arp_requests_out, s.counters.arp_replies_in, s.counters.arp_replies_out,
                s.counters.ipv4_in, s.counters.ignored, s.counters.udp_in, s.counters.udp_out, s.counters.udp_no_listener,
                s.counters.tcp_in, s.counters.tcp_out, s.counters.tcp_retransmits
            );
        }
    };
    line("after DHCP");
    if let Some(gateway) = status().map(|s| s.gateway).filter(|g| !g.is_unspecified()) {
        for seq in 1..=3u16 {
            match ping(gateway, seq, 2000) {
                Ok(ms) => crate::kprintln!("  net-diag    : ping {gateway}: reply in {ms} ms"),
                Err(err) => crate::kprintln!("  net-diag    : ping {gateway}: {err:?}"),
            }
        }
    }
    match resolve("ya.ru", 5000) {
        Ok(ip) => crate::kprintln!("  net-diag    : ya.ru -> {ip}"),
        Err(err) => crate::kprintln!("  net-diag    : ya.ru not resolved: {err:?}"),
    }
    for minute in 1..=10 {
        crate::sched::sleep_ms(60_000);
        line(&alloc::format!("{minute} min"));
    }
}

/// Адрес сервера имён, если он известен.
pub fn dns_server() -> Option<Ipv4> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref()?;
    let dns = if iface.dns.is_unspecified() { iface.cfg.dns2 } else { iface.dns };
    (!dns.is_unspecified() && iface.cfg.enabled).then_some(dns)
}

/// The alternate DNS server (25.11, «Альтернативный DNS-сервер»): asked when
/// the preferred one is silent.
pub fn dns_alternate() -> Option<Ipv4> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref()?;
    let dns = iface.cfg.dns2;
    (!dns.is_unspecified() && dns != iface.dns && iface.cfg.enabled).then_some(dns)
}

// ---------------------------------------------------------------------------
// Сокеты
// ---------------------------------------------------------------------------

/// Завести сокет для задачи.
pub fn socket_open(owner: TaskId) -> Result<usize, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    iface.sockets.open(owner).map_err(NetError::Socket)
}

/// Привязать сокет к порту; ноль — «любой свободный».
pub fn socket_bind(owner: TaskId, index: usize, port: u16) -> Result<u16, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    iface.sockets.bind(owner, index, port).map_err(NetError::Socket)
}

/// Запомнить собеседника.
pub fn socket_connect(
    owner: TaskId,
    index: usize,
    address: Ipv4,
    port: u16,
) -> Result<u16, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    iface
        .sockets
        .connect(owner, index, address, port)
        .map_err(NetError::Socket)
}

/// Отправить датаграмму собеседнику.
///
/// [`NetError::Pending`] означает, что ушёл запрос ARP и повторить стоит через
/// несколько миллисекунд. Ждать здесь нельзя: лок держит прерывания
/// запрещёнными, а ответ придёт задаче-приёмнику, которой для этого надо дать
/// поработать.
pub fn socket_send(owner: TaskId, index: usize, data: &[u8]) -> Result<usize, NetError> {
    if data.len() > socket::MAX_DATAGRAM {
        return Err(NetError::Socket(socket::SocketError::TooLong(data.len())));
    }
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    let (local_port, destination, remote_port) =
        iface.sockets.route(owner, index).map_err(NetError::Socket)?;

    let source = source_for(iface, destination);
    let mut message = [0u8; udp::HEADER + socket::MAX_DATAGRAM];
    let len = udp::write(
        &mut message,
        source,
        destination,
        local_port,
        remote_port,
        data,
    );
    send_ipv4(iface, destination, ipv4::PROTOCOL_UDP, &message[..len])?;
    iface.counters.udp_out += 1;
    // 23.12: the answer to it is not an unasked-for datagram (`filter`).
    filter::note_sent(local_port, destination, remote_port);
    if remote_port == 67 {
        iface.counters.dhcp_out += 1;
    }
    // Столбец «Сеть» диспетчера — уже без замка интерфейса: планировщик
    // берёт свой.
    drop(guard);
    crate::sched::charge_net(data.len());
    Ok(data.len())
}

/// Забрать принятую датаграмму, если она есть.
pub fn socket_recv(owner: TaskId, index: usize) -> Result<Option<socket::Received>, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    let taken = iface.sockets.take(owner, index).map_err(NetError::Socket)?;
    drop(guard);
    if let Some(received) = &taken {
        crate::sched::charge_net(received.data.len());
    }
    Ok(taken)
}

// ---------------------------------------------------------------------------
// Соединения TCP — то, чем пользуются программы
// ---------------------------------------------------------------------------

/// Завести соединение (пока ни к кому не подключённое).
pub fn stream_open(owner: TaskId) -> Result<usize, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    iface.streams.open(owner).map_err(NetError::Stream)
}

/// Привязать к порту.
pub fn stream_bind(owner: TaskId, index: usize, port: u16) -> Result<u16, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    // Порт 0 — «выбери сам», как у Linux: свободный эфемерный сразу, и
    // `getsockname` его называет. Java (`ServerSocket(0)`) читает порт сразу
    // после `bind` и на нуле отвечает «Not bound» — Rider так и не открывал
    // сокет для своей половины на .NET (фаза 74).
    let port = if port == 0 { iface.sockets.pick_port().map_err(NetError::Socket)? } else { port };
    iface.streams.bind(owner, index, port).map_err(NetError::Stream)
}

/// Начать слушать входящие соединения.
pub fn stream_listen(owner: TaskId, index: usize) -> Result<(), NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    // `listen` без `bind` — тоже эфемерный порт, как у Linux.
    if iface.streams.get_mut(owner, index).map_err(NetError::Stream)?.local_port == 0 {
        let port = iface.sockets.pick_port().map_err(NetError::Socket)?;
        iface.streams.bind(owner, index, port).map_err(NetError::Stream)?;
    }
    iface.streams.listen(owner, index).map_err(NetError::Stream)?;
    drop(guard);
    // 23.12: a port moved in the file of its service (rdpd reads it by
    // itself) is let in from the moment the service listens on it.
    filter::refresh_services();
    Ok(())
}

/// Забрать установленное соединение из очереди слушающего.
///
/// Не ждёт: пустая очередь — это `None`, и программа сама решает, спать ей или
/// заняться другим.
pub fn stream_accept(owner: TaskId, index: usize) -> Result<Option<usize>, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    iface.streams.accept(owner, index).map_err(NetError::Stream)
}

/// Начать соединение.
pub fn stream_connect(
    owner: TaskId,
    index: usize,
    address: Ipv4,
    port: u16,
) -> Result<(), NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    if iface.address.is_unspecified() {
        return Err(NetError::NoAddress);
    }

    let now = crate::time::uptime_ms();
    // Локальный порт назначается из эфемерного диапазона тем же счётчиком, что
    // и у датаграмм: два диапазона на одну машину означали бы, что один и тот же
    // номер занят дважды разными протоколами — законно, но объяснять это себе
    // через полгода никому не нужно.
    let local = iface.sockets.pick_port().map_err(NetError::Socket)?;

    {
        let conn = iface.streams.get_mut(owner, index).map_err(NetError::Stream)?;
        let iss = stream::initial_sequence(now);
        conn.local_port = local;
        conn.remote = address;
        conn.remote_port = port;
        conn.snd_una = iss;
        conn.snd_nxt = iss;
        // Окно собеседника ещё неизвестно; до его `SYN` мы всё равно ничего не
        // отправим, кроме самого `SYN`.
        conn.snd_wnd = 0;
        // Наш `SYN` предлагает масштаб окна и SACK (22.12); согласуются они
        // ответом собеседника.
        conn.rcv_cap = stream::scaled_buffer();
        conn.state = stream::State::SynSent;
    }
    tcp_pump(iface, index);
    Ok(())
}

/// В каком состоянии соединение.
pub fn stream_state(owner: TaskId, index: usize) -> Result<(stream::State, bool, bool), NetError> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref().ok_or(NetError::NoDevice)?;
    let conn = iface.streams.get(owner, index).map_err(NetError::Stream)?;
    Ok((conn.state, conn.peer_closed, conn.reset))
}

/// Отдать байты на отправку. Возвращает, сколько принято.
pub fn stream_send(owner: TaskId, index: usize, data: &[u8]) -> Result<usize, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    let taken = {
        let conn = iface.streams.get_mut(owner, index).map_err(NetError::Stream)?;
        if conn.reset {
            return Err(NetError::Stream(stream::StreamError::Reset));
        }
        if !conn.state.is_open() {
            return Err(NetError::Stream(stream::StreamError::NotConnected));
        }
        if conn.closing {
            return Err(NetError::Stream(stream::StreamError::Closed));
        }
        // Буфер отправки — это ещё и окно повторной передачи: пока байт не
        // подтверждён, он обязан лежать здесь. Поэтому его размер и есть предел
        // того, сколько программа может отдать вперёд.
        let room = stream::SEND_BUFFER.saturating_sub(conn.send.len());
        if room == 0 {
            return Err(NetError::Stream(stream::StreamError::WouldBlock));
        }
        let taken = data.len().min(room);
        conn.send.extend(&data[..taken]);
        taken
    };
    tcp_pump(iface, index);
    drop(guard);
    crate::sched::charge_net(taken);
    Ok(taken)
}

/// Подсмотреть принятые байты, не забирая их (22.12, `MSG_PEEK`): окно и
/// очередь не меняются. Ноль — «пока ничего», как у [`stream_recv`].
pub fn stream_peek(owner: TaskId, index: usize, out: &mut [u8]) -> Result<usize, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    let conn = iface.streams.get_mut(owner, index).map_err(NetError::Stream)?;
    if conn.reset && conn.recv.is_empty() {
        return Err(NetError::Stream(stream::StreamError::Reset));
    }
    let taken = out.len().min(conn.recv.len());
    copy_from_deque(&conn.recv, &mut out[..taken]);
    Ok(taken)
}

/// Забрать принятые байты.
///
/// Ноль означает «пока ничего»; конец потока программа узнаёт по
/// [`stream_state`], где `peer_closed` — это чужой `FIN`.
pub fn stream_recv(owner: TaskId, index: usize, out: &mut [u8]) -> Result<usize, NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    let (taken, need_window_update) = {
        let conn = iface.streams.get_mut(owner, index).map_err(NetError::Stream)?;
        if conn.reset && conn.recv.is_empty() {
            return Err(NetError::Stream(stream::StreamError::Reset));
        }
        // Окно **до** чтения: по нему решается, узнал ли собеседник, что место
        // освободилось.
        let before = conn.room();
        let taken = out.len().min(conn.recv.len());
        // Двумя кусками памяти, а не по байту (22.12): на 100 МБ/с побайтовый
        // `drain` — заметная доля процессора сетевой задачи.
        copy_from_deque(&conn.recv, &mut out[..taken]);
        conn.recv.drain(..taken);
        stream::recv_held_sub(taken);
        // Место освободилось — отложенные сегменты «не по порядку» могли
        // теперь влезть.
        if !conn.ooo.is_empty() {
            conn.drain_out_of_order();
        }
        // Освободившееся место надо объявить: собеседник, которому мы сказали
        // «окно почти ноль», сам не догадается, что оно открылось, и будет
        // молчать до своего таймера настойчивости — а это секунды.
        //
        // Порог — целый сегмент (или половина буфера, если он меньше). Это
        // правило приёмной стороны из RFC 1122 §4.2.3.3 против «синдрома
        // глупого окна»: объявлять по байту значит звать собеседника прислать
        // байт, а молчать до полного нуля — значит останавливать поток на
        // каждом буфере.
        //
        // Дефект, который эта строка закрывает, стоил фазы 39. Условие было
        // `окно == 0`, и на потоковой загрузке оно почти никогда не выполнялось:
        // программа успевала прочитать раньше, чем последний сегмент добивал
        // окно до нуля, — обновление не уходило, отправитель ждал свой таймер по
        // пять секунд, и семьдесят семь мегабайт качались со скоростью около
        // трёх килобайт в секунду. На коротких обменах (SSH, эхо) этого не видно
        // вовсе: там окно не кончается.
        //
        // С масштабом окна (22.12) порог больше: окно объявляется кусками по
        // 128 байт, и «целый сегмент» в нём — почти ноль. Отправитель с
        // четырёхмегабайтным окном ждёт, пока оно не откроется хотя бы на
        // четверть, — меньшее открытие он и так увидит в ближайшем ответе.
        let threshold = if conn.wscale_ok {
            conn.capacity() / 4
        } else {
            usize::from(conn.peer_mss).max(536).min(stream::RECEIVE_BUFFER / 2)
        };
        let after = conn.room();
        (
            taken,
            taken > 0 && before < threshold && after >= threshold,
        )
    };
    if need_window_update {
        if let Some(conn) = iface.streams.at(index) {
            conn.need_ack = true;
        }
        tcp_pump(iface, index);
    }
    drop(guard);
    crate::sched::charge_net(taken);
    Ok(taken)
}

/// Скопировать начало очереди в `out` (длина `out` не больше очереди).
fn copy_from_deque(queue: &alloc::collections::VecDeque<u8>, out: &mut [u8]) {
    let (head, tail) = queue.as_slices();
    let first = out.len().min(head.len());
    out[..first].copy_from_slice(&head[..first]);
    let rest = out.len() - first;
    out[first..].copy_from_slice(&tail[..rest]);
}

/// Закрыть свою половину: отправить `FIN`, когда кончатся данные.
pub fn stream_shutdown(owner: TaskId, index: usize) -> Result<(), NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    {
        let conn = iface.streams.get_mut(owner, index).map_err(NetError::Stream)?;
        conn.closing = true;
    }
    tcp_pump(iface, index);
    Ok(())
}

/// Закрыть соединение и освободить слот.
pub fn stream_close(owner: TaskId, index: usize) -> Result<(), NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    // Проверка владельца обязательна и здесь: закрыть чужое соединение —
    // это разорвать чужую связь.
    iface.streams.get(owner, index).map_err(NetError::Stream)?;
    // Закрывают, не дочитав, — обрыв (`RST`), как у Linux (RFC 2525, 2.17).
    // Иначе собеседник, писавший в заполненное нами окно, ждёт его открытия
    // вечно: читать больше некому (фаза 74 — половина Rider на .NET встала в
    // `sendto` к закрывшемуся окну Rider, и шаблоны проектов не загрузились).
    let abort = iface.streams.get(owner, index).ok().and_then(|conn| {
        (!conn.recv.is_empty() && !conn.reset && conn.state != stream::State::Listen)
            .then_some((conn.local_port, conn.remote, conn.remote_port, conn.snd_nxt))
    });
    if let Some((local_port, remote, remote_port, sequence)) = abort {
        let out = tcp::Outgoing {
            source_port: local_port,
            destination_port: remote_port,
            sequence,
            acknowledgement: 0,
            flags: tcp::RST,
            window: 0,
            options: &[],
            payload: &[],
        };
        let mut buffer = [0u8; tcp::HEADER];
        let len = tcp::write(&mut buffer, source_for(iface, remote), remote, &out);
        if send_ipv4(iface, remote, ipv4::PROTOCOL_TCP, &buffer[..len]).is_ok() {
            iface.counters.tcp_out += 1;
            iface.counters.tcp_resets += 1;
        }
        iface.streams.close(index);
        return Ok(());
    }
    {
        let conn = iface.streams.get_mut(owner, index).map_err(NetError::Stream)?;
        // Соединение, которое ещё не установилось, просто забывается (RFC 793,
        // CLOSE в SYN-SENT): слать нечего и некому. Иначе `tcp_pump` отправил
        // бы `SYN` уже после того, как программа сдалась, а на ответ сервера
        // пришлось бы отвечать `RST` — соединения к тому времени нет.
        if conn.state == stream::State::SynSent {
            conn.state = stream::State::Closed;
        }
        conn.closing = true;
    }
    tcp_pump(iface, index);

    // Слот освобождается сразу, а не после завершения рукопожатия закрытия:
    // держать его до `TIME_WAIT` при восьми слотах на систему означало бы, что
    // три закрытых подряд соединения исчерпывают её.
    let finished = iface.streams.at(index).is_some_and(|conn| {
        matches!(
            conn.state,
            stream::State::Closed | stream::State::TimeWait | stream::State::Listen
        ) || conn.reset
    });
    if finished {
        iface.streams.close(index);
    }
    Ok(())
}

/// Что показывает команда оболочки.
pub fn stream_table() -> alloc::vec::Vec<(usize, &'static str, u16, Ipv4, u16, usize, usize)> {
    let guard = INTERFACE.lock();
    match guard.as_ref() {
        Some(iface) => iface
            .streams
            .describe()
            .map(|(index, state, local, remote, port, send, recv)| {
                (index, state.name(), local, remote, port, send, recv)
            })
            .collect(),
        None => alloc::vec::Vec::new(),
    }
}

/// Все сокеты стека с хозяевами — для Диспетчера задач (22.12,
/// `SYS_PROCINFO`): TCP ли, номер, хозяин, состояние, свой порт, собеседник,
/// байт в очередях отправки и приёма.
pub fn sockets_table() -> alloc::vec::Vec<(bool, usize, TaskId, &'static str, u16, Ipv4, u16, usize, usize)> {
    let guard = INTERFACE.lock();
    let Some(iface) = guard.as_ref() else {
        return alloc::vec::Vec::new();
    };
    let mut out = alloc::vec::Vec::new();
    for index in iface.streams.indices() {
        if let Some(conn) = iface.streams.peek(index) {
            out.push((true, index, conn.owner, conn.state.name(), conn.local_port, conn.remote, conn.remote_port, conn.send.len(), conn.recv.len()));
        }
    }
    for (index, owner, port, peer, queued) in iface.sockets.list() {
        let (remote, remote_port) = peer.unwrap_or((Ipv4::UNSPECIFIED, 0));
        out.push((false, index, owner, if port == 0 { "unbound" } else { "open" }, port, remote, remote_port, 0, queued));
    }
    out
}

/// Хозяин соединения TCP `index`; `None` — такого нет.
pub fn stream_owner(index: usize) -> Option<TaskId> {
    let guard = INTERFACE.lock();
    guard.as_ref()?.streams.peek(index).map(|conn| conn.owner)
}

/// Разорвать соединение TCP `index` хозяина `owner` по просьбе Диспетчера
/// задач (22.12): собеседнику — `RST`, программе — обрыв на ближайшем
/// чтении или записи (как от собеседника). Слот освобождает сама программа,
/// закрыв дескриптор: освободить его здесь значило бы отдать номер новому
/// соединению, пока старый дескриптор на него ещё указывает.
pub fn stream_abort(owner: TaskId, index: usize) -> Result<(), NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    let (local_port, remote, remote_port, sequence, rcv_nxt, open) = {
        let conn = iface.streams.get(owner, index).map_err(NetError::Stream)?;
        (conn.local_port, conn.remote, conn.remote_port, conn.snd_nxt, conn.rcv_nxt, conn.state.is_open() && conn.state != stream::State::Listen)
    };
    if open && !remote.is_unspecified() {
        let out = tcp::Outgoing {
            source_port: local_port,
            destination_port: remote_port,
            sequence,
            acknowledgement: rcv_nxt,
            flags: tcp::RST | tcp::ACK,
            window: 0,
            options: &[],
            payload: &[],
        };
        let mut buffer = [0u8; tcp::HEADER];
        let len = tcp::write(&mut buffer, source_for(iface, remote), remote, &out);
        if send_ipv4(iface, remote, ipv4::PROTOCOL_TCP, &buffer[..len]).is_ok() {
            iface.counters.tcp_out += 1;
            iface.counters.tcp_resets += 1;
        }
    }
    let conn = iface.streams.get_mut(owner, index).map_err(NetError::Stream)?;
    conn.reset = true;
    conn.state = stream::State::Closed;
    conn.send.clear();
    Ok(())
}

/// Кто прислал последнюю забранную датаграмму.
/// Готовность сокета-дескриптора для ожидания и `SYS_POLL` (фаза 65a):
/// `(есть что читать, можно писать, связь кончилась)`.
///
/// «Читать» у TCP — данные, конец потока, обрыв или ждущее соединение у
/// слушающего: на всём этом `read` или `accept` вернутся сразу. «Писать» —
/// соединение установлено и в буфере отправки есть место, — или оно
/// оборвалось: `write` вернётся сразу, с ошибкой.
pub fn stream_poll(owner: TaskId, index: usize) -> Result<(bool, bool, bool), NetError> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref().ok_or(NetError::NoDevice)?;
    let conn = iface.streams.get(owner, index).map_err(NetError::Stream)?;
    let readable = !conn.recv.is_empty()
        || conn.peer_closed
        || conn.reset
        || (conn.state == stream::State::Listen && !conn.backlog.is_empty());
    let room = conn.send.len() < stream::SEND_BUFFER;
    let writable = conn.reset || (conn.state.is_open() && !conn.closing && room);
    Ok((readable, writable, conn.reset || conn.peer_closed))
}

/// Что известно о соединении (фаза 65a): свой порт, собеседник, состояние,
/// конец от собеседника, обрыв.
pub fn stream_info(
    owner: TaskId,
    index: usize,
) -> Result<(u16, Ipv4, u16, stream::State, bool, bool), NetError> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref().ok_or(NetError::NoDevice)?;
    let conn = iface.streams.get(owner, index).map_err(NetError::Stream)?;
    Ok((conn.local_port, conn.remote, conn.remote_port, conn.state, conn.peer_closed, conn.reset))
}

/// Сколько принятых байт соединения ждут программу (`FIONREAD`).
pub fn stream_pending(owner: TaskId, index: usize) -> Result<usize, NetError> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref().ok_or(NetError::NoDevice)?;
    Ok(iface.streams.get(owner, index).map_err(NetError::Stream)?.recv.len())
}

/// Что известно о сокете UDP (фаза 65a): свой порт, получатель, отправитель
/// последней датаграммы, есть ли что читать.
pub fn socket_info(
    owner: TaskId,
    index: usize,
) -> Result<(u16, Option<(Ipv4, u16)>, Option<(Ipv4, u16)>, bool), NetError> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref().ok_or(NetError::NoDevice)?;
    iface.sockets.describe(owner, index).map_err(NetError::Socket)
}

pub fn socket_peer(owner: TaskId, index: usize) -> Result<Option<(Ipv4, u16)>, NetError> {
    let guard = INTERFACE.lock();
    let iface = guard.as_ref().ok_or(NetError::NoDevice)?;
    iface.sockets.last_peer(owner, index).map_err(NetError::Socket)
}

/// Закрыть сокет.
pub fn socket_close(owner: TaskId, index: usize) -> Result<(), NetError> {
    let mut guard = INTERFACE.lock();
    let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
    iface.sockets.close(owner, index).map_err(NetError::Socket)
}

/// Закрыть всё, что осталось от задачи.
///
/// Вызывается на **всех** путях выхода программы, включая снятие по отказу:
/// порт, оставшийся занятым после падения, не освободится уже никогда.
pub fn close_owner(owner: TaskId) -> usize {
    let mut guard = INTERFACE.lock();
    match guard.as_mut() {
        // Соединения TCP закрываются здесь же и грубо — слот освобождается без
        // прощального `FIN`. Это правильно: программы, которая могла бы
        // договориться о закрытии, больше нет, а собеседник узнает об обрыве по
        // `RST` на первый же свой сегмент.
        Some(iface) => iface.sockets.close_owner(owner) + iface.streams.close_owner(owner),
        None => 0,
    }
}

/// Перебрать живые записи таблицы ARP.
///
/// Возвращает копию, а не итератор по таблице: итератор держал бы лок ровно
/// столько, сколько печатает вызывающий, — то есть пока задача-приёмник ждёт
/// своей очереди обработать кадр.
pub fn arp_table() -> alloc::vec::Vec<(Ipv4, Mac, u64)> {
    let now = crate::time::uptime_ms();
    let guard = INTERFACE.lock();
    match guard.as_ref() {
        Some(iface) => iface.table.iter(now).collect(),
        None => alloc::vec::Vec::new(),
    }
}

/// Задача, забирающая кадры у карты.
///
/// Лок берётся на каждый кадр отдельно, а не на весь обход: обработка одного
/// кадра — это микросекунды, а очередь, забитая под завязку, иначе означала бы
/// шестнадцать кадров подряд с запрещёнными прерываниями.
pub fn service_task() {
    let mut frame = [0u8; FRAME_MAX];
    loop {
        let mut batch = 0usize;
        loop {
            let mut guard = INTERFACE.lock();
            let Some(iface) = guard.as_mut() else {
                // Карты не стало — такого сегодня не бывает, но задача, которая
                // в этом случае крутилась бы вхолостую, была бы хуже.
                return;
            };
            let Some(len) = iface.device.receive(&mut frame) else {
                flush_acks(iface);
                break;
            };
            // A switched-off adapter (25.11) still empties the card's ring —
            // and drops what came: the machine is not on this network now.
            if !iface.cfg.enabled {
                iface.counters.ignored += 1;
                continue;
            }
            // Кадр разбирается под тем же локом: ответ на него уйдёт через ту
            // же карту, и отпускать лок между «поняли, что это ARP-запрос» и
            // «ответили на него» незачем. Чистые подтверждения — после пачки
            // (не дольше 16 кадров).
            iface.defer_acks = true;
            handle(iface, &frame[..len]);
            iface.defer_acks = false;
            batch += 1;
            if batch % 4 == 0 {
                flush_acks(iface);
            }
        }
        // Петля — тем же разбором. Ответ на кадр петли может лечь в ту же
        // очередь (SYN → SYN-ACK), и он разберётся этим же циклом.
        loop {
            let mut guard = INTERFACE.lock();
            let Some(iface) = guard.as_mut() else {
                return;
            };
            let Some(looped) = iface.looped.pop_front() else {
                break;
            };
            handle(iface, &looped);
        }

        // Таймеры TCP крутятся здесь же, а не отдельной задачей: повторная
        // передача — это отправка, и делать её из второго места значило бы
        // второй лок или второй порядок его захвата.
        //
        // Заодно — как ждать дальше. Спрашивается на каждом обороте, а не раз
        // при старте: петлю машины без сети (`Loopback`, будит как прерывание)
        // может заменить пришедшая позже USB-карта без прерываний.
        let interrupts = {
            let mut guard = INTERFACE.lock();
            match guard.as_mut() {
                Some(iface) => {
                    tcp_tick(iface);
                    iface.device.interrupts()
                }
                None => false,
            }
        };
        // Пришедшее разобрано и таймеры отработали — тем, кто ждёт сокетов
        // (фаза 65a): данные, соединение, место, конец. Замок сети к этому
        // мгновению отпущен: ждущий проверяет сокет под ним же.
        crate::io_events::notify();

        // Cable or Wi-Fi (03.12), once a second.
        let now = crate::time::uptime_ms();
        if now.saturating_sub(PRIORITY_AT.load(Ordering::Relaxed)) >= 1_000 {
            PRIORITY_AT.store(now, Ordering::Relaxed);
            priority_check();
            link_watch();
        }

        // Как ждать — решает карта, а не эта задача.
        //
        // Карта с прерываниями: спим, пока не придёт кадр, но не дольше срока
        // таймеров TCP. Ожидание «прерывание **или** срок» — не удобство:
        // повторная передача идёт по времени, и молчащая сеть не разбудит
        // никого, а соединение обязано закрыться само.
        //
        // Карта без прерываний (e1000, atl1c, GICv3 без MSI): будильник каждые
        // пять миллисекунд, ровно как до фазы 52. Опрос никуда не делся — он
        // перестал быть единственным способом.
        if interrupts {
            crate::sched::block_on_irq_until(IRQ_SOURCE, TCP_TICK_MS, || {
                FRAME_PENDING.swap(false, Ordering::AcqRel)
            });
            FRAME_PENDING.store(false, Ordering::Release);
        } else if batch > 0 {
            // Polled card under load (25.11, hw-log19: the RTL8125 ring
            // overflowed during a 40 MB page): frames came this pass, more
            // are likely — look again after a millisecond, not five.
            crate::sched::sleep_ms(1);
        } else {
            crate::sched::sleep_ms(POLL_INTERVAL_MS);
        }
    }
}

/// Разобрать принятый кадр и, если он того требует, ответить.
fn handle(iface: &mut Interface, frame: &[u8]) {
    let Some(parsed) = eth::parse(frame) else {
        iface.counters.ignored += 1;
        return;
    };

    // Кадр, адресованный не нам и не всем, приходить не должен: карта фильтрует
    // по своему адресу сама. Проверка здесь потому, что «не должен» — это
    // свойство сегодняшней карты, а не закон природы: в неразборчивом режиме или
    // на чужом железе такие кадры пойдут, и разбирать их как свои значит
    // отвечать за чужой адрес.
    if parsed.destination != iface.mac && parsed.destination != eth::BROADCAST {
        iface.counters.ignored += 1;
        return;
    }

    match parsed.kind {
        eth::TYPE_ARP => handle_arp(iface, parsed.payload),
        eth::TYPE_IPV4 => handle_ipv4(iface, parsed.payload),
        _ => iface.counters.ignored += 1,
    }
}

fn handle_arp(iface: &mut Interface, payload: &[u8]) {
    let Some(packet) = arp::parse(payload) else {
        iface.counters.ignored += 1;
        return;
    };
    let now = crate::time::uptime_ms();

    // Отправитель запоминается в любом случае — и у запроса, и у ответа: тот,
    // кто нас спрашивает, и есть тот, кому мы сейчас будем отвечать.
    if !packet.sender_ip.is_unspecified() {
        iface.table.remember(packet.sender_ip, packet.sender_mac, now);
    }

    match packet.operation {
        arp::REQUEST => {
            iface.counters.arp_requests_in += 1;
            // Отвечаем только за свой адрес и только если он у нас есть.
            // Система без адреса, отвечающая на ARP, — это машина, которая
            // объявляет себя владельцем чужого адреса.
            if iface.address.is_unspecified() || packet.target_ip != iface.address {
                return;
            }
            let mut buffer = [0u8; eth::HEADER + arp::PACKET];
            eth::write_header(&mut buffer, packet.sender_mac, iface.mac, eth::TYPE_ARP);
            arp::write(
                &mut buffer[eth::HEADER..],
                arp::REPLY,
                iface.mac,
                iface.address,
                packet.sender_mac,
                packet.sender_ip,
            );
            if iface.device.send(&buffer).is_ok() {
                iface.counters.arp_replies_out += 1;
            }
        }
        arp::REPLY => {
            iface.counters.arp_replies_in += 1;
            // Соединения, которые упёрлись в неизвестный аппаратный адрес,
            // будятся сразу, а не по своему таймеру. Разница — десятки
            // миллисекунд на каждом первом обращении к новому собеседнику, и
            // она видна: без этого первый же сегмент к нему всегда «теряется».
            let waiting: alloc::vec::Vec<usize> = iface
                .streams
                .indices()
                .filter(|index| {
                    iface
                        .streams
                        .peek(*index)
                        .is_some_and(|conn| conn.remote == packet.sender_ip)
                })
                .collect();
            for index in waiting {
                tcp_pump(iface, index);
            }
        }
        _ => iface.counters.ignored += 1,
    }
}

fn handle_ipv4(iface: &mut Interface, payload: &[u8]) {
    let Some(packet) = ipv4::parse(payload) else {
        iface.counters.ignored += 1;
        return;
    };
    iface.counters.ipv4_in += 1;

    // Свой адрес, широковещательный адрес сети и «всем» — три случая, в которых
    // пакет наш. Остальное не наше: маршрутизацией мы не занимаемся, и молча
    // обрабатывать чужой пакет значило бы притворяться маршрутизатором.
    let ours = packet.destination == iface.address
        // Петля (`127.0.0.0/8`): такие пакеты приходят только из своей же
        // очереди, наружу они не уходят.
        || packet.destination.is_loopback()
        || packet.destination.is_broadcast()
        || (!iface.netmask.is_unspecified()
            && packet.destination == iface.address.network_broadcast(iface.netmask))
        // LLMNR and mDNS groups — queries for our name (`lan` responder).
        || matches!(packet.destination.to_bytes(), [224, 0, 0, 251 | 252])
        // Пока адреса нет, «наш» — это любой пакет, который карта нам отдала:
        // она уже отфильтровала кадры по аппаратному адресу, а сервер DHCP
        // вправе ответить на предлагаемый адрес, которого у нас ещё нет.
        // Отбросить такой ответ значит никогда не получить адрес и остаться в
        // этом состоянии навсегда.
        || iface.address.is_unspecified();
    if !ours {
        iface.counters.ignored += 1;
        return;
    }

    if packet.protocol == ipv4::PROTOCOL_UDP {
        handle_udp(iface, packet.source, packet.destination, packet.payload);
        return;
    }

    if packet.protocol == ipv4::PROTOCOL_TCP {
        // Сегмент копируется на стек: разбор одалживает кадр приёмного буфера,
        // а ответ на этот же сегмент уйдёт через тот же буфер, и держать
        // заимствование до отправки нельзя.
        let mut segment = [0u8; FRAME_MAX];
        let len = packet.payload.len().min(FRAME_MAX);
        segment[..len].copy_from_slice(&packet.payload[..len]);
        let source = packet.source;
        let destination = packet.destination;
        handle_tcp(iface, source, destination, len, &segment);
        return;
    }

    if packet.protocol != ipv4::PROTOCOL_ICMP {
        iface.counters.ignored += 1;
        return;
    }

    let Some(echo) = icmp::parse(packet.payload) else {
        iface.counters.ignored += 1;
        return;
    };

    match echo.kind {
        icmp::ECHO_REQUEST => {
            iface.counters.echo_requests_in += 1;
            // Отвечать от имени адреса, которого нет, нельзя: ответ уйдёт с
            // источником 0.0.0.0 и будет отброшен на той стороне.
            if iface.address.is_unspecified() {
                return;
            }
            // Данные возвращаются как есть — на этом держится вся проверка:
            // отвечающий обязан вернуть их без изменений.
            let mut message = [0u8; FRAME_MAX];
            let len = icmp::write(
                &mut message,
                icmp::ECHO_REPLY,
                echo.id,
                echo.sequence,
                echo.data,
            );
            if send_ipv4(iface, packet.source, ipv4::PROTOCOL_ICMP, &message[..len]).is_ok() {
                iface.counters.echo_replies_out += 1;
            }
        }
        icmp::ECHO_REPLY => {
            iface.counters.echo_replies_in += 1;
            iface.last_reply = Some(Reply {
                from: packet.source,
                id: echo.id,
                sequence: echo.sequence,
                at_ms: crate::time::uptime_ms(),
            });
        }
        _ => iface.counters.ignored += 1,
    }
}

fn handle_udp(iface: &mut Interface, source: Ipv4, destination: Ipv4, payload: &[u8]) {
    let Some(datagram) = udp::parse(source, destination, payload) else {
        iface.counters.ignored += 1;
        return;
    };
    iface.counters.udp_in += 1;
    if datagram.source_port == 67 && datagram.destination_port == 68 {
        iface.counters.dhcp_in += 1;
    }

    // 23.12: the filter of incoming datagrams (`filter`).
    if !filter::admits(filter::Proto::Udp, datagram.destination_port, source, datagram.source_port, iface.address, iface.netmask) {
        return;
    }
    if !iface.sockets.deliver(
        datagram.destination_port,
        source,
        datagram.source_port,
        datagram.payload,
    ) {
        // Никто не слушает. Полагалось бы ответить ICMP «порт недостижим», и
        // когда-нибудь мы это сделаем; пока — счётчик, потому что молчание в
        // ответ на датаграмму и молчание из-за поломки выглядят одинаково.
        iface.counters.udp_no_listener += 1;
    }
}

// ---------------------------------------------------------------------------
// TCP
// ---------------------------------------------------------------------------

/// Разобрать сегмент и продвинуть автомат соединения.
fn handle_tcp(
    iface: &mut Interface,
    source: Ipv4,
    destination: Ipv4,
    len: usize,
    buffer: &[u8; FRAME_MAX],
) {
    let Some(segment) = tcp::parse(source, destination, &buffer[..len]) else {
        iface.counters.ignored += 1;
        return;
    };
    iface.counters.tcp_in += 1;

    let now = crate::time::uptime_ms();
    let existing = iface
        .streams
        .lookup(segment.destination_port, source, segment.source_port);

    let Some(index) = existing else {
        // Соединения нет. Либо это `SYN` кому-то слушающему, либо сегмент,
        // адресованный никому.
        if segment.has(tcp::SYN) && !segment.has(tcp::ACK) {
            // 23.12: a connection the filter does not let in gets no answer at
            // all (no `RST`), as with Windows: the port stays silent.
            if !filter::admits(filter::Proto::Tcp, segment.destination_port, source, segment.source_port, iface.address, iface.netmask) {
                return;
            }
            if let Some(listener) = iface.streams.listener_for(segment.destination_port) {
                let iss = stream::initial_sequence(now);
                if let Some(index) = iface.streams.accept_syn(
                    listener,
                    source,
                    segment.source_port,
                    segment.sequence,
                    segment.window,
                    segment.mss,
                    segment.wscale,
                    segment.sack_permitted,
                    iss,
                ) {
                    tcp_pump(iface, index);
                    return;
                }
                // Очередь слушателя переполнена или слотов не осталось. Отказ
                // сегментом `RST` честнее молчания: клиент узнает сразу, а не
                // будет повторять `SYN` до своего таймаута.
            }
        }
        if !segment.has(tcp::RST) {
            tcp_reject(iface, source, &segment);
        }
        return;
    };

    // Сегмент, оборвавший связь, — это конец без переписки: ни подтверждений,
    // ни ответного `RST`, иначе два стека забросают друг друга ими.
    if segment.has(tcp::RST) {
        if let Some(conn) = iface.streams.at(index) {
            conn.reset = true;
            conn.state = stream::State::Closed;
        }
        return;
    }

    let mut hand_over = false;
    let mut send_reset = false;

    if let Some(conn) = iface.streams.at(index) {
        let syn = segment.has(tcp::SYN);
        // Ответ на наш `SYN` решает, согласован ли масштаб окна и SACK: мы их
        // предложили, и действуют они, только если собеседник ответил тем же
        // (RFC 7323 §1.3, RFC 2018 §2).
        if syn && conn.state == stream::State::SynSent {
            if let Some(shift) = segment.wscale {
                conn.wscale_ok = true;
                conn.snd_shift = shift.min(14);
            }
            conn.sack_ok = segment.sack_permitted;
        }
        conn.snd_wnd = conn.peer_window(segment.window, syn);
        if !segment.payload.is_empty() {
            conn.rcv_at = now;
        }
        if let Some(mss) = segment.mss {
            conn.peer_mss = mss.clamp(536, tcp::MSS as u16);
        }

        match conn.state {
            stream::State::SynSent => {
                if segment.has(tcp::SYN) && segment.has(tcp::ACK) {
                    // Подтверждение обязано покрывать наш `SYN` и ничего сверх:
                    // всё прочее означает собеседника, отвечающего не нам.
                    if segment.acknowledgement == conn.snd_nxt {
                        conn.rcv_nxt = segment.sequence.wrapping_add(1);
                        conn.acknowledge(segment.acknowledgement, now);
                        conn.state = stream::State::Established;
                        conn.need_ack = true;
                    } else {
                        send_reset = true;
                    }
                } else if segment.has(tcp::SYN) {
                    // Одновременное открытие: оба послали `SYN`. Редкость, но
                    // законная, и без этой ветки соединение зависло бы.
                    conn.rcv_nxt = segment.sequence.wrapping_add(1);
                    conn.state = stream::State::SynReceived;
                    conn.need_ack = true;
                }
            }
            stream::State::SynReceived => {
                if segment.has(tcp::ACK) && segment.acknowledgement == conn.snd_nxt {
                    conn.acknowledge(segment.acknowledgement, now);
                    conn.state = stream::State::Established;
                    hand_over = conn.listener.is_some();
                    // Данные могли приехать вместе с подтверждением.
                    conn.accept_data(segment.sequence, segment.payload);
                }
            }
            stream::State::Established
            | stream::State::FinWait1
            | stream::State::FinWait2
            | stream::State::CloseWait
            | stream::State::Closing
            | stream::State::LastAck => {
                if segment.has(tcp::ACK) {
                    conn.on_ack(segment.acknowledgement, segment.payload.is_empty(), now);
                }
                conn.accept_data(segment.sequence, segment.payload);

                // `FIN` считается принятым, только если он ровно на границе
                // потока: закрытие, признанное раньше пропущенных данных, — это
                // потерянный хвост файла.
                let fin_here = segment.has(tcp::FIN)
                    && segment.sequence.wrapping_add(segment.payload.len() as u32)
                        == conn.rcv_nxt;
                if fin_here && !conn.peer_closed {
                    conn.peer_closed = true;
                    conn.rcv_nxt = conn.rcv_nxt.wrapping_add(1);
                    conn.need_ack = true;
                }

                // Наш `FIN` подтверждён, если подтверждение дошло до `snd_nxt`,
                // а `FIN` занимает последний номер.
                let our_fin_acked = conn.fin_sent && conn.snd_una == conn.snd_nxt;

                conn.state = match (conn.state, fin_here || conn.peer_closed, our_fin_acked) {
                    (stream::State::Established, true, _) => stream::State::CloseWait,
                    (stream::State::FinWait1, true, true) => {
                        conn.expires_at = stream::time_wait_until(now);
                        stream::State::TimeWait
                    }
                    (stream::State::FinWait1, true, false) => stream::State::Closing,
                    (stream::State::FinWait1, false, true) => stream::State::FinWait2,
                    (stream::State::FinWait2, true, _) => {
                        conn.expires_at = stream::time_wait_until(now);
                        stream::State::TimeWait
                    }
                    (stream::State::Closing, _, true) => {
                        conn.expires_at = stream::time_wait_until(now);
                        stream::State::TimeWait
                    }
                    (stream::State::LastAck, _, true) => stream::State::Closed,
                    (state, _, _) => state,
                };
            }
            stream::State::TimeWait => {
                // Запоздавший сегмент старого соединения: подтверждаем и
                // продлеваем ожидание, чтобы собеседник успел закончить.
                conn.need_ack = true;
                conn.expires_at = stream::time_wait_until(now);
            }
            stream::State::Closed | stream::State::Listen => {}
        }
    }

    if send_reset {
        tcp_reject(iface, source, &segment);
        iface.streams.close(index);
        return;
    }
    if hand_over {
        iface.streams.hand_to_listener(index);
    }
    tcp_pump(iface, index);

    // Закрытое соединение, которое никто не забирал (его не отдали программе),
    // убирается сразу: слот дороже истории.
    let orphan = iface
        .streams
        .at(index)
        .is_some_and(|conn| conn.state == stream::State::Closed && conn.listener.is_some());
    if orphan {
        iface.streams.close(index);
    }
}

/// Ответить `RST` на сегмент, которому некуда прийти.
fn tcp_reject(iface: &mut Interface, source: Ipv4, segment: &tcp::Segment<'_>) {
    // Номера в отказе выбираются по правилу RFC 793: если подтверждения не
    // было, отказ несёт нулевой номер и подтверждает всё, что пришло; иначе
    // берётся номер из подтверждения. Промах здесь означает `RST`, который
    // собеседник законно проигнорирует.
    let (sequence, acknowledgement, flags) = if segment.has(tcp::ACK) {
        (segment.acknowledgement, 0, tcp::RST)
    } else {
        (
            0,
            segment.sequence.wrapping_add(segment.span()),
            tcp::RST | tcp::ACK,
        )
    };

    let out = tcp::Outgoing {
        source_port: segment.destination_port,
        destination_port: segment.source_port,
        sequence,
        acknowledgement,
        flags,
        window: 0,
        options: &[],
        payload: &[],
    };
    let mut buffer = [0u8; tcp::HEADER];
    let len = tcp::write(&mut buffer, source_for(iface, source), source, &out);
    if send_ipv4(iface, source, ipv4::PROTOCOL_TCP, &buffer[..len]).is_ok() {
        iface.counters.tcp_out += 1;
        iface.counters.tcp_resets += 1;
    }
}

/// Отправить отложенные подтверждения (см. [`Interface::defer_acks`]).
fn flush_acks(iface: &mut Interface) {
    let pending: alloc::vec::Vec<usize> =
        iface.streams.indices().collect::<alloc::vec::Vec<_>>().into_iter().filter(|i| iface.streams.at(*i).is_some_and(|c| c.need_ack)).collect();
    for index in pending {
        tcp_pump(iface, index);
    }
}

/// Отправить всё, что соединение задолжало: `SYN`, данные, `FIN`, подтверждение.
fn tcp_pump(iface: &mut Interface, index: usize) {
    let now = crate::time::uptime_ms();

    loop {
        // Решение принимается по копии полей: дальше начнётся отправка, а она
        // одалживает интерфейс целиком.
        let Some(conn) = iface.streams.at(index) else { return };
        if conn.reset {
            return;
        }

        let state = conn.state;
        let mut flags = 0u8;
        let mut syn_options = None;
        let mut take = 0usize;
        let mut fin = false;

        match state {
            // Свой `SYN` предлагает всё (22.12); `SYN-ACK` — то, что предложил
            // собеседник.
            stream::State::SynSent if conn.snd_nxt == conn.snd_una => {
                flags = tcp::SYN;
                syn_options = Some((Some(stream::WINDOW_SHIFT), true));
            }
            stream::State::SynReceived if conn.snd_nxt == conn.snd_una => {
                flags = tcp::SYN | tcp::ACK;
                syn_options = Some((conn.wscale_ok.then_some(stream::WINDOW_SHIFT), conn.sack_ok));
            }
            stream::State::Established | stream::State::CloseWait => {
                take = conn.sendable();
                if take > 0 {
                    flags = tcp::ACK | tcp::PSH;
                } else if conn.closing && !conn.fin_sent && conn.in_flight() == 0 {
                    flags = tcp::ACK | tcp::FIN;
                    fin = true;
                } else if conn.need_ack && (!iface.defer_acks || conn.ack_now) {
                    flags = tcp::ACK;
                } else {
                    return;
                }
            }
            stream::State::FinWait1
            | stream::State::Closing
            | stream::State::LastAck
            | stream::State::FinWait2
            | stream::State::TimeWait => {
                if conn.closing && !conn.fin_sent && conn.in_flight() == 0 {
                    flags = tcp::ACK | tcp::FIN;
                    fin = true;
                } else if conn.need_ack {
                    flags = tcp::ACK;
                } else {
                    return;
                }
            }
            _ => return,
        }

        // Опции: в `SYN` — MSS, масштаб и SACK; в остальных — блоки SACK,
        // пока в потоке дыра (22.12). Место опций вычитается из данных:
        // сегмент обязан остаться в MTU.
        let mut options = [0u8; tcp::OPTIONS_MAX];
        let options_len = match syn_options {
            Some((shift, sack)) => tcp::syn_options(&mut options, shift, sack),
            None if flags & tcp::ACK != 0 => {
                let mut blocks = [(0u32, 0u32); 4];
                let count = conn.sack_blocks(&mut blocks);
                tcp::sack_options(&mut options, &blocks[..count])
            }
            None => 0,
        };
        take = take.min(tcp::MSS - options_len);

        // Данные берутся из очереди отправки начиная с того места, докуда уже
        // дошли: `send` хранит всё от `snd_una`, а отправлять надо от `snd_nxt`.
        let mut payload = [0u8; tcp::MSS];
        let offset = conn.in_flight() as usize;
        for (at, byte) in conn.send.iter().skip(offset).take(take).enumerate() {
            payload[at] = *byte;
        }

        let out_seq = conn.snd_nxt;
        let out_ack = conn.rcv_nxt;
        let window = conn.window_field(flags & tcp::SYN != 0);
        let local_port = conn.local_port;
        let remote = conn.remote;
        let remote_port = conn.remote_port;

        let out = tcp::Outgoing {
            source_port: local_port,
            destination_port: remote_port,
            sequence: out_seq,
            acknowledgement: out_ack,
            flags,
            window,
            options: &options[..options_len],
            payload: &payload[..take],
        };
        let mut buffer = [0u8; tcp::HEADER + tcp::OPTIONS_MAX + tcp::MSS];
        let source = source_for(iface, remote);
        let len = tcp::write(&mut buffer, source, remote, &out);

        match send_ipv4(iface, remote, ipv4::PROTOCOL_TCP, &buffer[..len]) {
            Ok(()) => {}
            // Очередь карты полна (23.12) - то же самое: сегмент не ушёл, но
            // уйдёт. Без таймера `SYN` и запрос, которым не досталось места,
            // не отправлялись уже никогда, и соединение молчало вечно.
            Err(NetError::Pending | NetError::Device(CardError::Busy)) => {
                // Адрес соседа ещё выясняется. Ничего не потеряно: таймер
                // повторной передачи пришлёт нас сюда снова.
                if let Some(conn) = iface.streams.at(index) {
                    conn.arm(now);
                    if conn.retransmit_at == 0 {
                        conn.retransmit_at = now + 50;
                    }
                }
                return;
            }
            Err(_) => return,
        }
        iface.counters.tcp_out += 1;

        let Some(conn) = iface.streams.at(index) else { return };
        conn.need_ack = false;
        conn.ack_now = false;
        let mut span = take as u32;
        if flags & tcp::SYN != 0 || fin {
            span += 1;
        }
        conn.snd_nxt = conn.snd_nxt.wrapping_add(span);
        if fin {
            conn.fin_sent = true;
            conn.state = match conn.state {
                stream::State::CloseWait => stream::State::LastAck,
                stream::State::Established => stream::State::FinWait1,
                state => state,
            };
        }
        // Быстрый повтор - один сегмент, дальше с прежнего места.
        if span > 0 {
            conn.resent();
        }
        if span > 0 {
            conn.arm(now);
            // One round-trip sample at a time, never on a repeat (Karn).
            conn.time_segment(out_seq.wrapping_add(span), now);
        }
        // Больше отправлять нечего — выходим; иначе цикл продолжит выгребать
        // очередь по сегменту за виток.
        if span == 0 {
            return;
        }
    }
}

/// Тик таймеров: повторная передача и `TIME_WAIT`.
fn tcp_tick(iface: &mut Interface) {
    stream::set_wireless(iface.device.wireless());
    let now = crate::time::uptime_ms();
    let indices: alloc::vec::Vec<usize> = iface.streams.indices().collect();

    for index in indices {
        if iface.streams.expired(index, now) {
            iface.streams.close(index);
            continue;
        }

        let mut retransmit = false;
        let mut dead = false;
        // Повтор ли это на самом деле. Сегмент, который **не ушёл** (адрес
        // соседа выяснялся, и отправка вернула `Pending`), приходит сюда по
        // тому же таймеру, но повторной передачей не является: первая попытка
        // просто состоится сейчас. Считать её повтором значит завести счётчик,
        // который на исправной сети никогда не ноль, — то есть бесполезный.
        let mut counted = false;
        if let Some(conn) = iface.streams.at(index) {
            // Quiet for a second: the receive buffer's memory goes back (22.12).
            conn.trim(now);
            // An acknowledgement that covered only part of what is in flight
            // stops the timer (`acknowledge`), and with nothing new to send
            // nobody started it again: a lost segment at the tail then waited
            // forever (25.11, page loads stalling in OBSOS). Re-arm here.
            conn.arm(now);
            if conn.timed_out(now) {
                if conn.in_flight() == 0 {
                    // Таймер сработал, а повторять нечего: всё, что мы
                    // отправляли, подтверждено. Так живёт **скачивающий** —
                    // запрос ушёл и подтверждён вместе с первым куском ответа, а
                    // дальше от нас идут одни подтверждения.
                    //
                    // Дефект, который эта ветка закрывает, стоил фазы 39: без
                    // неё каждое такое срабатывание считалось неудачей, шесть
                    // подряд объявляли соединение мёртвым — и загрузка образа
                    // обрывалась на исправной связи через полминуты, «reset»
                    // приходил от **нас**, а выглядело это как обрыв у сервера.
                    // Заметно это стало только здесь: до сети по TCP ходили
                    // короткие обмены, где мы всегда что-нибудь отправляем.
                    conn.disarm();
                    // Но «в полёте ничего» бывает и потому, что сегмент **не
                    // ушёл**: адрес шлюза выяснялся, отправка вернула `Pending`
                    // и завела этот таймер на 50 мс. Сняв его молча, мы теряли
                    // `SYN` навсегда: соединение висело в `syn-sent`, программа
                    // сдавалась по сроку, а при закрытии `SYN` наконец уходил —
                    // и на ответ сервера мы же отвечали `RST` (26.09.2026,
                    // первое соединение с настоящим сервером обновлений). Попытка
                    // отправить задолженное дешёвая: нечего — `tcp_pump`
                    // вернётся сразу. Повтором она не считается.
                    retransmit = true;
                } else if conn.gave_up() {
                    dead = true;
                } else {
                    counted = conn.snd_nxt != conn.snd_una;
                    conn.back_off(now);
                    // The first retransmissions of a boot to the log, with
                    // the round trip measured: whether they are losses or a
                    // timer too short for a loaded machine.
                    if counted && RETRANSMITS_TOLD.fetch_add(1, Ordering::Relaxed) < 20 {
                        crate::kprintln!(
                            "  tcp         : retransmit to {}:{} after {} ms (srtt {} ms, try {})",
                            conn.remote, conn.remote_port, conn.rto_ms / 2, conn.srtt_ms, conn.retries
                        );
                    }
                    // Go-Back-N: всё неподтверждённое отправляется заново с
                    // головы окна. Выборочного повтора у нас нет, потому что
                    // нет и выборочных подтверждений.
                    conn.snd_nxt = conn.snd_una;
                    conn.forget_recovery();
                    conn.fin_sent = false;
                    retransmit = true;
                }
            }
        }

        if dead {
            // Собеседник молчит столько, сколько мы согласны ждать. Соединение
            // объявляется оборванным, а не остаётся висеть: программа должна
            // получить отказ, а не ждать вечно.
            if let Some(conn) = iface.streams.at(index) {
                conn.reset = true;
                conn.state = stream::State::Closed;
            }
            iface.counters.tcp_timeouts += 1;
            continue;
        }
        if retransmit {
            if counted {
                iface.counters.tcp_retransmits += 1;
            }
            tcp_pump(iface, index);
        }
    }
}

/// Адрес отправителя для пакета на `destination`: в сеть петли — `127.0.0.1`,
/// как у Linux, иначе — свой.
///
/// Один и тот же в заголовке IP и в контрольной сумме TCP/UDP. С адресом
/// машины ответ сервера на петле приходил «от» `10.0.2.15`, а соединение
/// клиента было записано как соединение с `127.0.0.1`: ответ своего
/// соединения не находил, стек отвечал `RST`, и вход в Rider через Chromium
/// кончался «localhost refused to connect» (27.10).
fn source_for(iface: &Interface, destination: Ipv4) -> Ipv4 {
    if destination.is_loopback() { Ipv4::LOOPBACK } else { iface.address }
}

/// Отправить пакет IPv4.
///
/// Возвращает [`NetError::Pending`], если аппаратный адрес получателя ещё
/// неизвестен: запрос ARP при этом уже отправлен, и повторить попытку имеет
/// смысл через несколько миллисекунд. Придерживать пакет до ответа мы не
/// будем — см. заголовок [`arp`].
fn send_ipv4(
    iface: &mut Interface,
    destination: Ipv4,
    protocol: u8,
    payload: &[u8],
) -> Result<(), NetError> {
    // Петля: себе — не в карту, а в очередь, которую сетевая задача разберёт
    // как принятые кадры. Адрес отправителя — свой, тот же, что в
    // контрольной сумме TCP и UDP; ответ на него снова попадёт сюда.
    if destination.is_loopback() || (!iface.address.is_unspecified() && destination == iface.address) {
        let total = eth::HEADER + ipv4::HEADER + payload.len();
        if total > FRAME_MAX {
            return Err(NetError::Device(CardError::TooLong(total)));
        }
        let id = iface.next_id;
        iface.next_id = iface.next_id.wrapping_add(1);
        let mut frame = alloc::vec![0u8; total];
        eth::write_header(&mut frame, iface.mac, iface.mac, eth::TYPE_IPV4);
        ipv4::write_header(&mut frame[eth::HEADER..], source_for(iface, destination), destination, protocol, payload.len(), id);
        frame[eth::HEADER + ipv4::HEADER..].copy_from_slice(payload);
        iface.looped.push_back(frame);
        on_interrupt();
        return Ok(());
    }

    // Отправлять, не имея адреса, вообще-то нельзя: ответ пришёл бы на
    // `0.0.0.0`. Ровно одно исключение — широковещательный пакет, и оно не
    // придумано для удобства: клиент DHCP обязан спросить адрес **до** того, как
    // адрес у него появится, и делает это с `0.0.0.0` на `255.255.255.255`. Так
    // написано в RFC 2131, и без этого исключения аренду взять невозможно.
    if iface.address.is_unspecified() && !destination.is_broadcast() {
        return Err(NetError::NoAddress);
    }
    // «Отключить» in «Сетевые подключения» (25.11): nothing leaves the card.
    if !iface.cfg.enabled {
        return Err(NetError::NoAddress);
    }

    // Куда отдавать кадр: получателю напрямую, если он в нашей сети, и шлюзу
    // во всех остальных случаях. Это и есть вся таблица маршрутов, какая
    // сегодня существует.
    // Multicast (224.0.0.0/4: LLMNR, mDNS, WS-Discovery of `lan`) goes
    // straight onto the link, to the group's Ethernet address.
    let multicast = destination.0 >> 28 == 0xE;
    let next_hop = if destination.same_network(iface.address, iface.netmask)
        || destination.is_broadcast()
        || multicast
    {
        destination
    } else if !iface.gateway.is_unspecified() {
        iface.gateway
    } else {
        return Err(NetError::NoRoute);
    };

    let target_mac = if next_hop.is_broadcast()
        || (!iface.netmask.is_unspecified()
            && next_hop == iface.address.network_broadcast(iface.netmask))
    {
        eth::BROADCAST
    } else if multicast {
        let [_, b, c, d] = destination.to_bytes();
        [0x01, 0x00, 0x5e, b & 0x7f, c, d]
    } else {
        let now = crate::time::uptime_ms();
        match iface.table.lookup(next_hop, now) {
            Some(mac) => {
                if iface.table.ask_again(next_hop, now) {
                    request_arp(iface, next_hop);
                }
                mac
            }
            None => {
                request_arp(iface, next_hop);
                return Err(NetError::Pending);
            }
        }
    };

    let total = eth::HEADER + ipv4::HEADER + payload.len();
    if total > FRAME_MAX {
        return Err(NetError::Device(CardError::TooLong(total)));
    }

    let id = iface.next_id;
    iface.next_id = iface.next_id.wrapping_add(1);

    let mut frame = [0u8; FRAME_MAX];
    eth::write_header(&mut frame, target_mac, iface.mac, eth::TYPE_IPV4);
    ipv4::write_header(
        &mut frame[eth::HEADER..],
        iface.address,
        destination,
        protocol,
        payload.len(),
        id,
    );
    frame[eth::HEADER + ipv4::HEADER..total].copy_from_slice(payload);
    if multicast {
        // Link-local groups: TTL 1 (LLMNR, WS-Discovery), 255 for mDNS
        // (RFC 6762 section 11); the header checksum follows the TTL.
        let header = &mut frame[eth::HEADER..eth::HEADER + ipv4::HEADER];
        header[8] = if destination.to_bytes() == [224, 0, 0, 251] { 255 } else { 1 };
        header[10] = 0;
        header[11] = 0;
        let sum = ipv4::checksum(&[&*header]);
        header[10..12].copy_from_slice(&sum.to_be_bytes());
    }

    iface.device.send(&frame[..total]).map_err(NetError::Device)
}

/// Спросить, у кого этот адрес.
fn request_arp(iface: &mut Interface, target: Ipv4) {
    let mut buffer = [0u8; eth::HEADER + arp::PACKET];
    eth::write_header(&mut buffer, eth::BROADCAST, iface.mac, eth::TYPE_ARP);
    arp::write(
        &mut buffer[eth::HEADER..],
        arp::REQUEST,
        iface.mac,
        iface.address,
        // Кого ищем — тот и неизвестен: поле аппаратного адреса получателя в
        // запросе заполняется нулями.
        [0u8; 6],
        target,
    );
    if iface.device.send(&buffer).is_ok() {
        iface.counters.arp_requests_out += 1;
    }
}

/// Спросить у сервера имён адрес.
///
/// Работает поверх тех же сокетов, что и программы, и от имени той задачи,
/// которая спрашивает: отдельного пути «для ядра» здесь нет намеренно — сокет,
/// который никому не принадлежит, некому закрыть, если спрашивающего снимут
/// посреди ожидания.
pub fn resolve(name: &str, timeout_ms: u64) -> Result<Ipv4, NetError> {
    /// Сколько раз переспросить, если ответа нет. UDP не обещает доставки, и
    /// один потерянный запрос не повод объявлять имя несуществующим.
    const ATTEMPTS: u32 = 3;

    // Имя, записанное адресом, не спрашивают: `ping 10.0.2.2` не должен зависеть
    // от того, поднялся ли сервер имён.
    if let Some(address) = Ipv4::parse(name) {
        return Ok(address);
    }
    if name.is_empty() || name.len() > dns::MAX_NAME {
        return Err(NetError::BadName);
    }

    let server = dns_server().ok_or(NetError::NoAddress)?;
    let owner = crate::sched::current();
    let index = socket_open(owner)?;

    // Дальше — только через `finish`: сокет обязан закрыться на любом пути,
    // включая отказ, иначе эфемерный порт останется занятым до конца работы
    // задачи.
    let result = resolve_with(owner, index, server, name, timeout_ms, ATTEMPTS);
    let _ = socket_close(owner, index);
    // The preferred server is silent — ask the alternate one (25.11).
    if let (Err(NetError::Timeout), Some(alternate)) = (result, dns_alternate()) {
        let index = socket_open(owner)?;
        let again = resolve_with(owner, index, alternate, name, timeout_ms, ATTEMPTS);
        let _ = socket_close(owner, index);
        return again;
    }
    result
}

fn resolve_with(
    owner: TaskId,
    index: usize,
    server: Ipv4,
    name: &str,
    timeout_ms: u64,
    attempts: u32,
) -> Result<Ipv4, NetError> {
    socket_bind(owner, index, 0)?;
    socket_connect(owner, index, server, dns::PORT)?;

    // Идентификатор запроса берётся из часов: случайности в системе пока нет, а
    // постоянный идентификатор означал бы, что ответ на прошлый вопрос сходит за
    // ответ на новый.
    let id = (crate::time::uptime_ms() as u16) | 1;

    let mut query = [0u8; dns::MAX_NAME + 32];
    let len = dns::write_query(&mut query, id, name).ok_or(NetError::BadName)?;

    for _ in 0..attempts {
        // Отправка может не удаться, пока выясняется адрес шлюза.
        let deadline = crate::time::uptime_ms() + timeout_ms;
        loop {
            match socket_send(owner, index, &query[..len]) {
                Ok(_) => break,
                // Очередь карты полна - подождать, как адреса шлюза.
                Err(NetError::Pending | NetError::Device(CardError::Busy)) if crate::time::uptime_ms() < deadline => {
                    crate::sched::sleep_ms(POLL_INTERVAL_MS);
                }
                Err(err) => return Err(err),
            }
        }

        while crate::time::uptime_ms() < deadline {
            if let Some(answer) = socket_recv(owner, index)? {
                // Ответ не от того, кого спрашивали, не считается — на
                // эфемерный порт может прийти что угодно.
                if answer.from == server && answer.port == dns::PORT {
                    if let Some(address) = dns::parse_answer(&answer.data, id) {
                        return Ok(address);
                    }
                    // Ответ разобран и говорит «нет такого имени» — переспрашивать
                    // бессмысленно, это ответ, а не потеря.
                    return Err(NetError::NoSuchName);
                }
            }
            crate::sched::sleep_ms(2);
        }
    }
    Err(NetError::Timeout)
}

/// Отправить эхо-запрос и дождаться ответа.
///
/// Возвращает время в миллисекундах, за которое ответ вернулся. Лок берётся
/// только на сами операции с картой: ожидание идёт со сном, а спать под
/// [`SpinLock`] нельзя — он держит прерывания запрещёнными.
pub fn ping(target: Ipv4, sequence: u16, timeout_ms: u64) -> Result<u64, NetError> {
    /// Данные эхо-запроса: их отвечающий обязан вернуть без изменений.
    const PAYLOAD: &[u8] = b"FossAi says hello, please send it back";

    let started = crate::time::uptime_ms();
    let deadline = started + timeout_ms;

    // Отправка может не удаться с первого раза: аппаратный адрес получателя
    // сначала надо спросить, а ответ придёт не мгновенно.
    loop {
        let attempt = {
            let mut guard = INTERFACE.lock();
            let iface = guard.as_mut().ok_or(NetError::NoDevice)?;
            let mut message = [0u8; icmp::HEADER + PAYLOAD.len()];
            let len = icmp::write(&mut message, icmp::ECHO_REQUEST, ECHO_ID, sequence, PAYLOAD);
            // Прошлый ответ забывается перед отправкой, а не после: иначе ответ
            // на предыдущий запрос сошёл бы за ответ на этот.
            iface.last_reply = None;
            let result = send_ipv4(iface, target, ipv4::PROTOCOL_ICMP, &message[..len]);
            if result.is_ok() {
                iface.counters.echo_requests_out += 1;
            }
            result
        };
        match attempt {
            Ok(()) => break,
            Err(NetError::Pending) => {
                if crate::time::uptime_ms() >= deadline {
                    return Err(NetError::Timeout);
                }
                crate::sched::sleep_ms(POLL_INTERVAL_MS);
            }
            Err(err) => return Err(err),
        }
    }

    let sent_at = crate::time::uptime_ms();
    loop {
        {
            let guard = INTERFACE.lock();
            let iface = guard.as_ref().ok_or(NetError::NoDevice)?;
            if let Some(reply) = iface.last_reply {
                // Сверяются все три поля: чужой ответ, пришедший в это же
                // окно, не должен засчитаться за наш.
                if reply.id == ECHO_ID && reply.sequence == sequence && reply.from == target {
                    return Ok(reply.at_ms.saturating_sub(sent_at));
                }
            }
        }
        if crate::time::uptime_ms() >= deadline {
            return Err(NetError::Timeout);
        }
        crate::sched::sleep_ms(1);
    }
}
