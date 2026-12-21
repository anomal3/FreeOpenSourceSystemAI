//! Драйвер контроллера xHCI: от поиска на шине PCI до отчётов клавиатуры.
//!
//! # Как события доходят до драйвера
//!
//! Прерыванием — с Phase 18; до неё кольцо событий опрашивалось сто раз в
//! секунду. Разница не в задержке (10 мс для клавиатуры незаметны, задержка
//! самого USB того же порядка), а в том, что опрашивающая задача просыпалась
//! независимо от того, происходило ли хоть что-нибудь: за двадцать секунд —
//! две тысячи пробуждений, каждое с переключением контекста и обращениями к
//! регистрам. По прерываниям на том же отрезке их пятьдесят.
//!
//! Путь прерывания от устройства PCIe до обработчика — это MSI-X: устройство
//! не поднимает линию, а **пишет по адресу**, и что произойдёт от этой записи,
//! решает контроллер прерываний. Поэтому арх-часть отвечает ровно на один
//! вопрос — «куда и что писать» ([`crate::arch::interrupts::alloc_msi`]):
//!
//! * на x86-64 адрес опознаёт локальный APIC, а данные несут номер вектора,
//!   уже стоящего в IDT; разбирать `_PRT` из ACPI (то есть писать интерпретатор
//!   AML) не нужно — ради этого MSI-X и выбран вместо INTx;
//! * на AArch64 запись перехватывает приставка GICv2m и превращает её в обычное
//!   SPI. Оно обязано быть объявлено срабатывающим **по фронту**: запись — это
//!   импульс, и уровневое прерывание не доставляется вовсе, молча.
//!
//! Сам драйвер от этого не изменился: обработчик подтверждает прерывание и
//! будит задачу, а разбирает кольцо по-прежнему она — [`Controller::service`],
//! та же самая, что вызывалась по таймеру. Разбор в обработчике означал бы
//! сотни микросекунд с запрещёнными прерываниями, то есть ровно ту болезнь, от
//! которой прерывания лечат.
//!
//! Контроллер без MSI-X (Intel 7-й серии и xHCI VirtualBox, `8086:1e31`)
//! берёт MSI, а без него — линию `INTx` по `_PRT` (фаза 68k). Линия уровневая
//! и бывает общей, поэтому обработчик подтверждает прерывание сам, по
//! адресам регистров, не дожидаясь лока контроллера, и не трогает чужое.
//!
//! Машина, где не сложился ни один путь, остаётся на опросе, и это видно в
//! `usb`: счётчик `irqs` равен нулю. Отказываться от работающей клавиатуры из-за
//! отсутствия прерываний было бы странно.
//!
//! # Сколько устройств
//!
//! Все, что висят на корневых портах и понимают boot-протокол HID: сейчас это
//! клавиатура и мышь, каждая в своём слоте, со своим кольцом точки прерываний и
//! своим разборщиком отчётов. События приходят в одно кольцо на весь
//! контроллер, поэтому передача опознаётся по номеру слота из самого события —
//! иначе отчёт мыши достался бы клавиатуре.
//!
//! Хабы USB 2.0 драйвер проходит с фазы 68l: на настоящем ПК клавиатура и
//! мышь часто висят за хабом — передняя панель корпуса, хаб ноутбука или
//! монитора. Устройству за хабом контроллер нужен путь (route string, по
//! четыре бита на ярус), а медленному устройству за быстрым хабом — ещё и
//! транслятор этого хаба (TT). Об изменениях на своих портах хаб сообщает
//! точкой прерываний, и разбирает их та же задача, что и корневые порты.
//! Хабы USB 3 (свой дескриптор, `SET_HUB_DEPTH`) не проходятся: такой хаб
//! виден системе дважды, и клавиатура с мышью висят на его половине USB 2.
//!
//! # Порядок инициализации
//!
//! Он задан спецификацией (xHCI 1.2, 4.2) и переставлять его нельзя:
//!
//! 1. остановить контроллер и сбросить его — прошивка оставила его настроенным
//!    под себя, с собственными кольцами в памяти, которую ядро уже раздало;
//! 2. дождаться `CNR`: пока стоит этот бит, запись в регистры теряется молча;
//! 3. сообщить число слотов, массив контекстов, кольцо команд, кольцо событий;
//! 4. и только потом разрешить работу — контроллер начинает читать кольца
//!    немедленно, поэтому все они обязаны существовать заранее.

pub mod regs;
pub mod ring;

use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use crate::acpi::AcpiError;
use crate::input;
use crate::time;
use crate::kprintln;
use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{MapError, PAGE_SIZE, PhysAddr};
use crate::pci;
use crate::usb::hid::{REPORT_LEN, Reader, choose_reader};
use crate::usb::{self, Attached, HidInterface, Stage, Timeout, sleep_ms};

use alloc::vec::Vec;

use regs::Registers;
use ring::{EventRing, Ring, Trb};

/// Сколько дескрипторов в кольце. 256 — это 4 КиБ, то есть ровно страница; для
/// клавиатуры хватило бы и восьми, но страница всё равно минимальная единица
/// выделения.
const RING_ENTRIES: usize = PAGE_SIZE / ring::TRB_LEN;

/// Сколько слотов устройств ядро просит у контроллера.
///
/// Шестнадцать с фазы 68l (было четыре): хаб занимает слот сам, а за ним —
/// клавиатура, мышь и всё, что воткнуто рядом. Просить много не вредно, но
/// каждый слот — это указатель в массиве контекстов, а массив контроллер
/// читает целиком.
const SLOTS_WANTED: u8 = 16;

/// Сколько хабов подряд драйвер готов пройти — как у EHCI.
const HUB_DEPTH_MAX: u8 = 3;
/// Где в буфере устройства лежит карта изменений хаба: вторая половина
/// страницы, чтобы ответ точки прерываний не затёр данные управляющей
/// передачи к тому же хабу, идущей одновременно.
const HUB_STATUS_OFFSET: usize = PAGE_SIZE / 2;
/// Пауза после включения питания портов хаба, если хаб не назвал свою.
const HUB_POWER_SETTLE_MS: u64 = 100;

// Запросы хаба (USB 2.0, 11.24).
const CLASS_HUB: u8 = 9;
const DESC_HUB: u8 = 0x29;
const HUB_REQ_GET_STATUS: u8 = 0;
const HUB_REQ_CLEAR_FEATURE: u8 = 1;
const HUB_REQ_SET_FEATURE: u8 = 3;
const HUB_TO_HUB: u8 = 0x20;
const HUB_TO_PORT: u8 = 0x23;
const HUB_FROM_HUB: u8 = 0xA0;
const HUB_FROM_PORT: u8 = 0xA3;
const FEATURE_PORT_RESET: u8 = 4;
const FEATURE_PORT_POWER: u8 = 8;
/// `C_PORT_CONNECTION`; остальные признаки изменений порта идут за ним подряд.
const FEATURE_C_PORT_FIRST: u8 = 16;
const HUB_PORT_CONNECTION: u16 = 1 << 0;
const HUB_PORT_ENABLE: u16 = 1 << 1;
const HUB_PORT_RESET: u16 = 1 << 4;
const HUB_PORT_LOW_SPEED: u16 = 1 << 9;
const HUB_PORT_HIGH_SPEED: u16 = 1 << 10;
const HUB_CHANGE_CONNECTION: u16 = 1 << 0;
const HUB_CHANGE_RESET: u16 = 1 << 4;

/// Минимальная версия интерфейса. `0x0090` — это xHCI 0.9, черновик, который
/// встречался в первых чипсетах Intel и отличается расположением части полей.
const MIN_VERSION: u16 = 0x0090;

/// Сколько ждать сброса и запуска контроллера.
const RESET_TIMEOUT_MS: u64 = 1000;
/// Сколько ждать завершения команды.
const COMMAND_TIMEOUT_MS: u64 = 500;

/// Сколько ждать, пока прошивка отпустит контроллер. Столько же ждёт Linux.
const HANDOFF_TIMEOUT_MS: u64 = 1000;

/// Расширенная возможность USB Legacy Support (xHCI 1.1, 7.1).
const EXT_CAP_LEGACY: u8 = 1;
/// `USBLEGSUP`, бит 16: контроллером владеет прошивка.
const LEGSUP_BIOS_OWNED: u32 = 1 << 16;
/// `USBLEGSUP`, бит 24: система просит контроллер себе.
const LEGSUP_OS_OWNED: u32 = 1 << 24;
/// `USBLEGCTLSTS` — сразу за `USBLEGSUP`.
const LEGCTLSTS_OFFSET: usize = 4;
/// Биты `USBLEGCTLSTS`, которые сохраняются: всё, кроме разрешений SMI. Маска
/// та же, что в Linux (`XHCI_LEGACY_DISABLE_SMI`).
const LEGCTLSTS_KEEP: u32 = (0x7 << 1) | (0xFF << 5) | (0x7 << 17);
/// Признаки случившихся SMI; сбрасываются записью единицы.
const LEGCTLSTS_SMI_EVENTS: u32 = 0x7 << 29;
/// Сколько ждать завершения передачи по управляющей точке.
const TRANSFER_TIMEOUT_MS: u64 = 500;
/// Сколько ждать окончания сброса порта.
const PORT_RESET_TIMEOUT_MS: u64 = 500;
/// Пауза после сброса порта: спецификация USB требует дать устройству время на
/// восстановление, прежде чем обращаться к нему (TRSTRCY, 10 мс).
///
/// 14.12: 50 мс, как у Linux (`hub_port_reset`: «TRSTRCY = 10 ms; plus some
/// extra»). Дешёвый приёмник 2,4 ГГц (0406:2814) на xHCI ThinkPad P52 через
/// 20 мс отвечал на `Address Device` ошибкой транзакции.
const PORT_RECOVERY_MS: u64 = 50;
/// Дебаунс подключения как у Linux (`hub_port_debounce`): подключение должно
/// простоять [`DEBOUNCE_STABLE_MS`] без `CSC`, шаг опроса
/// [`DEBOUNCE_STEP_MS`], ждём не дольше [`DEBOUNCE_TIMEOUT_MS`].
const DEBOUNCE_STABLE_MS: u64 = 100;
const DEBOUNCE_STEP_MS: u64 = 25;
const DEBOUNCE_TIMEOUT_MS: u64 = 1500;
/// После `SET_ADDRESS` (Address Device с BSR=0) устройству дают
/// успокоиться; USB 2.0 9.2.6.3 требует 2 мс, Linux ждёт 10.
const SET_ADDRESS_SETTLE_MS: u64 = 10;
/// Сколько раз пробовать поднять устройство на корневом порту, прежде чем
/// сказать «не опознано» (Linux `PORT_INIT_TRIES`).
const ATTACH_TRIES: u8 = 4;
/// Пауза между попытками (после Disable Slot и выключения порта).
const ATTACH_RETRY_MS: u64 = 150;

/// `Address Device`, бит 9: Block Set Address Request (xHCI 6.4.3.4).
const TRB_BSR: u32 = 1 << 9;

/// Тестовый крючок (14.12, сценарий `usb-retry`): столько ближайших попыток
/// выдать адрес «не удаются» с кодом 4 (USB transaction error), как на P52.
/// Ставит команда оболочки `usb fault N`.
static FAULT_ATTEMPTS: AtomicU32 = AtomicU32::new(0);

/// Сделать следующие `count` попыток адресации неудачными (тест).
pub fn inject_faults(count: u32) {
    FAULT_ATTEMPTS.store(count, Ordering::Relaxed);
}

/// Снять одну заказанную неудачу, если она есть.
fn take_fault() -> bool {
    // Подъём устройств идёт одной задачей: гонки здесь нет.
    let left = FAULT_ATTEMPTS.load(Ordering::Relaxed);
    if left == 0 {
        return false;
    }
    FAULT_ATTEMPTS.store(left - 1, Ordering::Relaxed);
    true
}
/// Интервал дебаунса USB 2.0 — сколько подключение обязано простоять, прежде чем
/// его сбрасывают (USB 2.0, 7.1.7.3).
///
/// Ядро приходит к портам сразу после того, как перезапустило контроллер, и
/// попадает ровно в то окно, когда порты ещё сбрасываются сами. VirtualBox в
/// этом окне запрос отбрасывает вслух («reset request is ignored, the device is
/// already resetting»), но порт всё равно отчитывается о завершении сброса, и
/// дальше драйвер разговаривает с устройством, которое его не слышало. Стоило
/// это того, что на VirtualBox/Apple Silicon клавиатура раз через раз
/// опознавалась вторым планшетом — с чужим `VID:PID` и чужим дескриптором
/// отчётов.
const PORT_DEBOUNCE_MS: u64 = 100;

/// Почему контроллер или устройство не заработали.
#[derive(Debug, Clone, Copy)]
pub enum XhciError {
    /// Не нашлось таблиц ACPI, а значит и окна конфигурационного пространства.
    Acpi(AcpiError),
    /// На шине нет контроллера с классом xHCI.
    NoController,
    /// Контроллеры USB есть, но все — не xHCI.
    ///
    /// Отдельно от [`XhciError::NoController`] потому, что лечится по-другому:
    /// там машина без шины USB, здесь — машина, которой нужен драйвер, которого
    /// у нас нет. Ровно это и случилось на VirtualBox, где по умолчанию дают
    /// OHCI; перепись выше уже назвала каждый найденный контроллер поимённо.
    OtherController,
    /// У контроллера не заполнен BAR0 — прошивка не выделила ему окно.
    NoBar,
    /// Окно регистров не удалось отобразить.
    Map(MapError),
    /// Версия интерфейса ниже той, с которой драйвер умеет работать.
    Version(u16),
    /// Контроллер не завершил сброс.
    ResetTimeout,
    /// Контроллер не запустился.
    StartTimeout,
    /// Не удалось выделить буфер под кольца или контексты.
    Dma(DmaError),
    /// Команда не завершилась за отведённое время.
    CommandTimeout(u32),
    /// Контроллер адресует только 32 бита, а окно DMA лежит выше 4 ГиБ.
    AddressWidth(u64),
    /// Команда завершилась ошибкой.
    CommandFailed { command: u32, code: u32 },
    /// Ни на одном порту нет подключённого устройства.
    ///
    /// Больше не возвращается перечислением: пустой перебор портов — это не
    /// ошибка, а машина без устройств, и говорит об этом строка журнала.
    /// Вариант оставлен потому, что подключение устройства на ходу (событие
    /// изменения порта) будет отвечать именно им.
    #[allow(dead_code)]
    NoDevice,
    /// Порт не вышел из сброса.
    PortResetTimeout(u8),
    /// Подключение на порту не устоялось за время дебаунса (14.12).
    Unstable(u8),
    /// Передача по управляющей точке не удалась.
    TransferFailed { code: u32 },
    /// Передача не завершилась за отведённое время.
    ///
    /// Несёт, сколько ядро прождало и по какому пределу вышло: часы и витки —
    /// два разных отказа, а выглядят они одинаково.
    TransferTimeout { waited_ms: u64, spun_out: bool },
    /// Дескриптор пришёл короче, чем должен быть.
    ShortDescriptor,
    /// Устройство есть, но интерфейса HID с точкой прерываний среди его
    /// интерфейсов нет.
    NoHid,
    /// Интерфейс HID есть, но понять его нечем: boot-протокола он не объявляет,
    /// а из дескриптора отчётов ничего пригодного не вышло.
    ///
    /// Отдельная ошибка, а не молчание: устройство при этом исправно, и разница
    /// между «на порту ничего нет» и «на порту есть то, чего мы не понимаем» —
    /// это разница между «купите мышь» и «допишите разбор».
    UnknownHid,
    /// Хаб не отдал свой дескриптор.
    HubDescriptor,
    /// Хаб USB 3: его драйвер не проходит.
    SuperSpeedHub,
    /// Хабы вложены глубже [`HUB_DEPTH_MAX`].
    TooDeep,
}

impl core::fmt::Display for XhciError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Acpi(err) => write!(f, "{err}"),
            Self::NoController => f.write_str("no xHCI controller on the PCI bus"),
            Self::OtherController => {
                f.write_str("the USB controllers here are not xHCI; see the list above")
            }
            Self::NoBar => f.write_str("the controller has no memory BAR assigned"),
            Self::Map(err) => write!(f, "mapping the register window failed: {err}"),
            Self::Version(version) => {
                write!(f, "interface version {version:#06x} predates xHCI 0.96")
            }
            Self::ResetTimeout => f.write_str("the controller did not finish its reset"),
            Self::StartTimeout => f.write_str("the controller did not start"),
            Self::Dma(err) => write!(f, "{err}"),
            Self::CommandTimeout(command) => write!(f, "command {command} never completed"),
            Self::AddressWidth(phys) => write!(
                f,
                "the controller addresses only 32 bits, but its rings lie at {phys:#x}, above 4 GiB"
            ),
            Self::CommandFailed { command, code } => write!(
                f,
                "command {command} failed: {} ({code})",
                ring::completion_name(*code)
            ),
            Self::NoDevice => f.write_str("no device is attached to any root port"),
            Self::PortResetTimeout(port) => write!(f, "port {port} did not leave reset"),
            Self::Unstable(port) => write!(
                f,
                "the connection on port {port} did not stay put for {DEBOUNCE_STABLE_MS} ms within {DEBOUNCE_TIMEOUT_MS} ms"
            ),
            Self::TransferFailed { code } => {
                write!(f, "control transfer failed: {} ({code})", ring::completion_name(*code))
            }
            Self::TransferTimeout { waited_ms, spun_out } => write!(
                f,
                "a control transfer never completed ({} after {waited_ms} ms)",
                if *spun_out { "ran out of spins" } else { "timed out by the clock" }
            ),
            Self::ShortDescriptor => f.write_str("the device returned a truncated descriptor"),
            Self::NoHid => f.write_str("the device has no HID interface with an interrupt endpoint"),
            Self::UnknownHid => f.write_str(
                "the HID interface declares no boot protocol and its report descriptor \
                 describes neither a pointer nor a keyboard",
            ),
            Self::HubDescriptor => f.write_str("the hub did not return its descriptor"),
            Self::SuperSpeedHub => f.write_str(
                "USB 3 hubs are not walked; keyboards and mice sit on the hub's USB 2 half",
            ),
            Self::TooDeep => f.write_str("hubs are nested deeper than the driver goes"),
        }
    }
}

impl From<DmaError> for XhciError {
    fn from(err: DmaError) -> Self {
        Self::Dma(err)
    }
}

/// Подключённое устройство.
struct Device {
    slot: u8,
    /// Корневой порт, к которому она подключена — сама или через хабы.
    port: u8,
    /// Место за хабом; у устройства на корневом порту — пустое.
    place: Place,
    /// Скорость: нужна детям хаба (транслятор) и его точке прерываний.
    speed: u32,
    /// Если это хаб — его порты.
    hub: Option<Hub>,
    /// Если это накопитель — его bulk-точки (фаза 68n).
    storage: Option<Storage>,
    /// Если это сетевая функция — её bulk-точки и буферы (фаза 68p).
    net: Option<Net>,
    /// Остальные интерфейсы HID того же устройства (0.8): у приёмника
    /// «клавиатура с тачпадом» нулевой интерфейс — клавиатура, а указатель —
    /// первый, и без них тачпад молчал.
    extra: Vec<ExtraHid>,
    /// Номер подъёма: слот после выдёргивания достаётся следующему
    /// устройству, а ссылка на накопитель не должна попасть в чужое.
    serial: u32,
    /// Контекст устройства: его заполняет контроллер, ядро только читает.
    context: DmaBuffer,
    /// Входной контекст: через него драйвер сообщает контроллеру, что менять.
    input: DmaBuffer,
    /// Кольцо управляющей точки.
    ep0: Ring,
    /// Кольцо точки прерываний, по которой приходят отчёты.
    interrupt: Ring,
    /// Идентификатор точки прерываний для дверного звонка.
    interrupt_target: u8,
    /// Буфер, в который контроллер складывает отчёт.
    report: DmaBuffer,
    /// Размер отчёта, который запрашивается у устройства.
    report_len: u16,
    /// Разбор отчётов в события.
    ///
    /// `None` до тех пор, пока не прочитаны дескрипторы: до этого момента ещё
    /// неизвестно, клавиатура это или мышь, а буфер уже используется — под сами
    /// дескрипторы. Отчёты в это время не запрашиваются.
    reader: Option<Reader>,
    /// Ждёт ли сейчас устройство отчёта (дескриптор в кольце).
    queued: bool,
    /// Кто изготовитель и что за модель — из дескриптора устройства.
    ///
    /// Хранится ради одного вопроса, на который иначе нечем ответить на машине
    /// без последовательного порта: «а это вообще разные устройства?». Два
    /// одинаковых идентификатора на двух портах означают одно устройство,
    /// увиденное дважды, и это совсем другая неисправность, чем «клавиатура
    /// разобрана как указатель».
    identity: (u16, u16),
    /// Длина дескриптора отчётов, по которому устройство разобрано; ноль —
    /// разбирали не по нему, а по boot-протоколу.
    described_by: u16,
    /// Номер поднятого интерфейса и сколько их всего у устройства.
    ///
    /// Второе число важнее первого: составное устройство — «мышь» с
    /// клавиатурой внутри — драйвер обслуживает только наполовину, и без этого
    /// числа вторая половина невидима.
    interface: (u8, u8),
    /// Interrupt OUT endpoint of an Xbox pad (24.11.2026): init, acks, LEDs.
    out: Option<OutPipe>,
    /// Размер пакета управляющей точки, записанный в контекст сейчас (14.12):
    /// с двухшаговой адресацией это уже не значение по скорости.
    max_packet0: u16,
}

impl Device {
    /// Does any interface of the device post as `protocol` (keyboard or
    /// pointer); a combo reader is both (03.12).
    fn has(&self, protocol: u8) -> bool {
        self.reader.as_ref().is_some_and(|reader| reader.has(protocol))
            || self.extra.iter().any(|entry| entry.reader.has(protocol))
    }

    /// One word for the device in bus events (03.12).
    fn kind(&self) -> &'static str {
        if self.hub.is_some() {
            "hub"
        } else if self.storage.is_some() {
            "storage"
        } else if self.net.is_some() {
            "net"
        } else if let Some(reader) = &self.reader {
            reader.name()
        } else {
            self.extra.first().map_or("unknown", |entry| entry.reader.name())
        }
    }
}

/// The word of a failed device in bus events: `unsupported` - it has nothing
/// the kernel can drive, `failed` - it did not answer (03.12).
const fn failure_kind(err: &XhciError) -> &'static str {
    match err {
        XhciError::NoHid | XhciError::UnknownHid | XhciError::SuperSpeedHub | XhciError::TooDeep => "unsupported",
        _ => "failed",
    }
}

/// Is another bring-up attempt worth it (14.12)? Not for a device the kernel
/// has no driver for, not without memory: the answer would be the same.
const fn retriable(err: &XhciError) -> bool {
    !matches!(
        err,
        XhciError::NoHid
            | XhciError::UnknownHid
            | XhciError::SuperSpeedHub
            | XhciError::TooDeep
            | XhciError::Dma(_)
            | XhciError::NoDevice
            | XhciError::Unstable(_)
    )
}

/// An interrupt OUT endpoint: its ring, doorbell target and a page of
/// [`OUT_SLOT`]-byte packet slots used round-robin.
struct OutPipe {
    ring: Ring,
    target: u8,
    buffer: DmaBuffer,
    next: usize,
    sent: u64,
}

/// One packet of an OUT pipe (GIP packets are at most 64 bytes).
const OUT_SLOT: usize = 64;

impl OutPipe {
    /// Queue `packet` and ring the doorbell.
    fn send(&mut self, regs: &Registers, slot: u8, packet: &[u8]) {
        let len = packet.len().min(OUT_SLOT);
        let at = (self.next % (PAGE_SIZE / OUT_SLOT)) * OUT_SLOT;
        self.next = self.next.wrapping_add(1);
        // SAFETY: the buffer is a page; `at + len` stays inside it.
        unsafe { core::ptr::copy_nonoverlapping(packet.as_ptr(), self.buffer.as_ptr::<u8>().add(at), len) };
        self.ring.push(Trb {
            parameter: self.buffer.phys().as_u64() + at as u64,
            status: len as u32,
            control: (ring::TRB_NORMAL << ring::TRB_TYPE_SHIFT) | ring::TRB_IOC,
        });
        self.sent += 1;
        // SAFETY: the descriptor is written before the doorbell.
        unsafe { regs.ring_doorbell(slot, self.target) };
    }
}

/// Где устройство стоит за хабом (фаза 68l).
#[derive(Clone, Copy, Default)]
struct Place {
    /// Слот хаба-родителя; ноль — устройство на корневом порту.
    parent: u8,
    /// Порт этого хаба.
    hub_port: u8,
    /// Route string: номер порта на каждом ярусе хабов, по четыре бита.
    route: u32,
    /// Сколько хабов над устройством.
    depth: u8,
    /// Транслятор для медленного устройства за быстрым хабом: слот хаба и
    /// его порт; нули — транслятор не нужен.
    tt: (u8, u8),
}

impl Place {
    /// Место устройства на порту `port` хаба `hub` при скорости `speed`.
    fn child(hub: &Device, port: u8, speed: u32) -> Self {
        let depth = hub.place.depth;
        // Портов с номером больше 15 в route string не бывает: поле
        // четырёхбитное, и число портов хаба этим же и ограничено.
        let route = hub.place.route | (u32::from(port.min(15)) << (4 * u32::from(depth)));
        // Транслятор — у ближайшего высокоскоростного хаба на пути.
        let tt = if speed == regs::SPEED_HIGH || speed >= regs::SPEED_SUPER {
            (0, 0)
        } else if hub.speed == regs::SPEED_HIGH {
            (hub.slot, port)
        } else {
            hub.place.tt
        };
        Self { parent: hub.slot, hub_port: port, route, depth: depth + 1, tt }
    }

    /// Название места для журнала.
    fn name(self, root: u8) -> alloc::string::String {
        if self.parent == 0 {
            alloc::format!("root port {root}")
        } else {
            alloc::format!("hub {} port {}", self.parent, self.hub_port)
        }
    }
}

/// Состояние хаба.
#[derive(Clone, Copy)]
struct Hub {
    ports: u8,
    /// Какие порты были заняты при последней сверке — по биту на порт.
    connected: u32,
    /// Карта изменений от точки прерываний хаба, ещё не разобранная: бит 0 —
    /// сам хаб, бит N — порт N.
    changed: u32,
}

/// Ещё один интерфейс HID устройства: своя точка прерываний на том же слоте.
struct ExtraHid {
    interface: u8,
    interrupt: Ring,
    target: u8,
    report: DmaBuffer,
    report_len: u16,
    reader: Reader,
    queued: bool,
    described_by: u16,
}

/// Что за устройство нашлось по дескрипторам.
enum Described {
    /// Первый интерфейс HID и остальные.
    Hid(HidInterface, Vec<HidInterface>),
    Hub(HubInterface),
    Storage(StorageInterface),
    Net(NetInterface),
    /// Xbox pad on its vendor interface (24.11.2026).
    Xbox(usb::gamepad::XboxInterface),
}

/// Сетевая функция USB (фаза 68p).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NetProtocol {
    /// RNDIS — так раздаёт интернет по кабелю Android.
    Rndis,
    /// CDC ECM — USB-Ethernet адаптеры (RTL8153 и подобные), модемы.
    Ecm,
}

/// Интерфейсы сетевой функции: управляющий и интерфейс данных с bulk-точками.
#[derive(Clone, Copy)]
struct NetInterface {
    protocol: NetProtocol,
    configuration: u8,
    control: u8,
    data: u8,
    /// Альтернатива интерфейса данных, у которой есть bulk-точки (у ECM — 1).
    data_alt: u8,
    bulk_in: u8,
    bulk_out: u8,
    in_packet: u16,
    out_packet: u16,
    /// Номер строки с адресом (ECM, `iMACAddress`); ноль — нет.
    mac_string: u8,
}

/// Сетевая функция: кольца, буферы приёма и передачи.
struct Net {
    found: NetInterface,
    bulk_in: Ring,
    bulk_out: Ring,
    in_target: u8,
    out_target: u8,
    /// Приёмные ячейки по [`NET_SLOT`] байт; адрес дескриптора у ячейки в
    /// полёте, ноль — свободна или ждёт разбора.
    rx: DmaBuffer,
    rx_trb: [u64; NET_RX_SLOTS],
    /// Принятое и не разобранное: ячейка и длина.
    rx_done: alloc::collections::VecDeque<(usize, usize)>,
    tx: DmaBuffer,
    tx_trb: [u64; NET_TX_SLOTS],
}

/// Размер ячейки приёма и передачи: кадр Ethernet с заголовком RNDIS (44
/// байта) — 1558; ячейки, выровненные на 2 КиБ, не пересекают границу 64 КиБ.
pub const NET_SLOT: usize = 2048;
const NET_RX_SLOTS: usize = 8;
const NET_TX_SLOTS: usize = 8;

/// Интерфейс накопителя Bulk-Only (класс 8, подкласс 6 — SCSI, протокол
/// 0x50) и его две bulk-точки.
/// Shared with EHCI (21.12).
#[derive(Clone, Copy)]
pub(super) struct StorageInterface {
    pub(super) configuration: u8,
    pub(super) interface: u8,
    /// Адреса точек с битом направления — для `CLEAR_FEATURE(ENDPOINT_HALT)`.
    pub(super) bulk_in: u8,
    pub(super) bulk_out: u8,
    pub(super) in_packet: u16,
    pub(super) out_packet: u16,
}

/// Накопитель: кольца bulk-точек, буфер данных и ожидаемое завершение.
struct Storage {
    found: StorageInterface,
    bulk_in: Ring,
    bulk_out: Ring,
    /// Идентификаторы контекстов точек — они же цели дверного звонка.
    in_target: u8,
    out_target: u8,
    /// Буфер данных. Одна передача — внутри окна `window`, не пересекающего
    /// границу 64 КиБ: так дескриптор передачи всегда один и цепочки не нужны.
    data: DmaBuffer,
    /// hw-log17: the 1 MiB buffer of a SuperSpeed disk - contiguous frames
    /// outside the 4 MiB DMA window (base, frames); `data` is then empty.
    big: Option<(crate::mm::PhysAddr, usize)>,
    window: (usize, usize),
    /// Адрес дескриптора, завершения которого ждут, и само завершение: код и
    /// остаток. Ставит [`Controller::handle_transfer_event`], кто бы ни
    /// разбирал кольцо событий.
    awaited: u64,
    done: Option<(u32, u32)>,
    /// TRBs of the transfer in flight (address, length) and whether its
    /// first event came (a short packet mid-TD is followed by one more).
    td: [(u64, u32); STORAGE_TD_MAX],
    td_count: usize,
    td_closed: bool,
    /// hw-log18: until this uptime (ns) the disk is "not answering" - its
    /// recovery (Bulk-Only reset) timed out, and every transfer fails at once
    /// instead of costing another reset under the controllers' lock.
    sick_until: u64,
}

impl Storage {
    /// The data buffer: the big frames or the DMA-window buffer.
    fn data_ptr(&self) -> *mut u8 {
        match self.big {
            Some((base, _)) => base.to_direct_map().as_usize() as *mut u8,
            // SAFETY: the buffer is mapped while the device is listed.
            None => unsafe { self.data.as_ptr::<u8>() },
        }
    }

    fn data_phys(&self) -> u64 {
        self.big.map_or_else(|| self.data.phys().as_u64(), |(base, _)| base.as_u64())
    }
}

/// Размер буфера данных накопителя (hw-log15: 128 KiB, was 32 KiB - every
/// command of a USB disk costs a round trip; 32 KiB if 128 do not fit).
const STORAGE_BUFFER: usize = 128 * 1024;
const STORAGE_BUFFER_SMALL: usize = 32 * 1024;
/// hw-log17: SuperSpeed disks get 1 MiB per command, like Linux usb-storage
/// (max_sectors 2048 for USB 3): a 128 KiB command paid CBW + CSW round
/// trips for every 128 KiB (57 k transfers per 30 s on D2R's disk). The
/// buffer is 64 KiB-aligned contiguous frames outside the DMA window (that
/// window is 4 MiB for all devices; x86_64 DMA is cache-coherent).
const STORAGE_BUFFER_SUPER: usize = 1024 * 1024;
/// Most TRBs in one storage transfer (1 MiB over 64 KiB boundaries: 16-17).
const STORAGE_TD_MAX: usize = STORAGE_BUFFER_SUPER / 0x1_0000 + 2;
/// `usbwin big|small` (hw-log17): new SuperSpeed disks get the 1 MiB buffer
/// (`big`, default) or the 128 KiB one as before (`small`, takes effect when
/// a disk is plugged). The command size is also capped at run time by
/// `usbwin KIB` (`usb::storage::WINDOW_CAP`).
pub static STORAGE_BIG: AtomicBool = AtomicBool::new(true);
/// Где в странице устройства лежат блоки команды (CBW) и состояния (CSW).
const STORAGE_CBW_OFFSET: usize = 0;
const STORAGE_CSW_OFFSET: usize = 512;
/// Класс, подкласс и протокол накопителя Bulk-Only с командами SCSI.
const CLASS_STORAGE: u8 = 8;
const SUBCLASS_SCSI: u8 = 6;
const PROTOCOL_BULK_ONLY: u8 = 0x50;

/// Счётчик подъёмов — см. [`Device::serial`].
static SERIALS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

/// Интерфейс хаба и его точка прерываний.
#[derive(Clone, Copy)]
struct HubInterface {
    configuration: u8,
    endpoint: u8,
    max_packet_size: u16,
    interval: u8,
}

/// Контроллер и подключённые к нему устройства.
pub struct Controller {
    regs: Registers,
    /// Массив адресов контекстов устройств.
    dcbaa: DmaBuffer,
    /// Массив адресов буферов-черновиков; `None`, если контроллер их не требует.
    /// Сами буферы владельца не имеют — окно DMA не умеет освобождать, и они
    /// живут до конца работы ядра.
    scratchpad: Option<DmaBuffer>,
    command: Ring,
    events: EventRing,
    /// Таблица сегментов кольца событий. Контроллер читает её при старте, но
    /// адрес должен оставаться действительным всё время работы.
    erst: DmaBuffer,
    /// Устройства в порядке подключения. Вектор, а не одно поле: клавиатура и
    /// мышь — это два слота, два кольца прерываний и два разбора отчётов.
    devices: Vec<Device>,
    /// Сколько событий разобрано — диагностика.
    events_seen: u64,
    /// Сколько раз разбор кольца упёрся в предел за один проход. Отличен от нуля
    /// означает, что контроллер отдаёт события быстрее, чем драйвер их забирает,
    /// — либо что кольцо испорчено и цикл не сходится.
    event_floods: u64,
    /// Сколько передач завершилось ошибкой.
    transfer_errors: u64,
    /// Устройство на шине: нужно после инициализации, чтобы настроить MSI-X —
    /// его таблица включается через конфигурационное пространство.
    device: pci::Device,
    /// Место в списке контроллеров и в таблице [`ACK`].
    index: usize,
    /// Сколько раз задача просыпалась и разбирала кольцо.
    ///
    /// Это и есть цена опроса, выраженная числом: при опросе счётчик растёт сто
    /// раз в секунду независимо от того, происходит ли хоть что-нибудь, и
    /// каждый его шаг — это переключение контекста, перебор кольца и обращения
    /// к регистрам контроллера.
    services: u64,
    /// Сколько корневых портов оказались занятыми при перечислении.
    ///
    /// Хранится затем, чтобы отличить «устройства нет» от «устройство есть, но
    /// поднять его не удалось». На машине без последовательного порта это
    /// единственный способ такое различить: журнала там не существует, а числа
    /// видны в оболочке.
    occupied: usize,
    /// Чем закончилась последняя неудачная попытка поднять устройство: порт,
    /// шаг и сама ошибка.
    last_error: Option<(u8, Stage, XhciError)>,
    /// Корневые порты, где подъём устройства не удался: порт, когда пробовать
    /// снова (мс) и сколько раз уже не вышло.
    ///
    /// 15.11, настольный ПК на AMD B840: какое-то встроенное устройство не
    /// поднималось, каждая попытка сбрасывала порт, сброс присылал событие
    /// порта, событие — новую пересборку, и задача USB крутилась в этом кругу,
    /// не разбирая кольца событий: мышь рывками, клавиши по три раза.
    failed_ports: Vec<(u8, u64, u8)>,
    /// Состав портов изменился: либо контроллер сообщил событием, либо это
    /// заметила сверка маски. Разбирает признак задача, а не тот, кто его
    /// поставил.
    ports_changed: bool,
    /// Какие порты были заняты при последней сверке — по биту на порт.
    ///
    /// Событию об изменении состояния порта верить можно, но нельзя **только**
    /// ему: гипервизор вправе подключить устройство так, что событие до нас не
    /// доедет, а маска всё равно изменится. Сверка стоит одного чтения регистра
    /// на порт и закрывает этот случай.
    connected: u32,
    /// Vendor and product of the last device whose bring-up failed (03.12):
    /// the bus event of a failed root port names it.
    failed_identity: (u16, u16),
    /// Слот последнего неудавшегося подъёма (14.12) — для строки отказа.
    failed_slot: u8,
}

impl Controller {
    /// Найти все контроллеры xHCI на шине (фаза 68m: у AMD их обычно два-три,
    /// у Intel бывает дополнительный на отдельной микросхеме).
    ///
    /// # Safety
    ///
    /// Ядро должно исполняться на собственных таблицах страниц, а память с
    /// таблицами ACPI — оставаться нетронутой.
    unsafe fn find_all(rsdp: u64) -> Result<(Vec<pci::Device>, bool), XhciError> {
        // SAFETY: контракт функции.
        let root = unsafe { pci::Root::discover(rsdp) }.map_err(XhciError::Acpi)?;
        kprintln!("  pci         : {root}");

        // Перепись идёт **до** поиска своего контроллера и печатается всегда.
        // Машина, на которой ввода нет, обязана сказать почему: «есть OHCI,
        // драйвера нет» и «шины USB нет вовсе» — разные болезни, а выглядят они
        // одинаково — мёртвой клавиатурой.
        //
        // SAFETY: контракт функции.
        let census = unsafe { super::survey::take(&root) };

        let mut found = Vec::new();
        // An Intel EHCI next to the xHCI: the ports may be shared (21.12,
        // see [`route_intel_ports`]).
        let mut intel_ehci = false;
        // SAFETY: контракт функции.
        unsafe {
            pci::for_each(&root, |device| {
                if device.class == pci::CLASS_SERIAL_BUS
                    && device.subclass == pci::SUBCLASS_USB
                    && device.prog_if == pci::PROG_IF_XHCI
                {
                    found.push(*device);
                }
                if device.class == pci::CLASS_SERIAL_BUS
                    && device.subclass == pci::SUBCLASS_USB
                    && device.prog_if == PROG_IF_EHCI
                    && device.vendor == usb_hid::intel::VENDOR_INTEL
                {
                    intel_ehci = true;
                }
                true
            });
        }
        if found.is_empty() {
            return Err(if census.found > 0 {
                XhciError::OtherController
            } else {
                XhciError::NoController
            });
        }
        Ok((found, intel_ehci))
    }

    /// Поднять контроллер. `index` — его место в списке контроллеров и в
    /// таблице подтверждений прерываний.
    ///
    /// # Safety
    ///
    /// Ядро должно исполняться на собственных таблицах страниц, прерывания —
    /// быть разрешены (ожидания опираются на таймер).
    unsafe fn init(device: pci::Device, index: usize) -> Result<Self, XhciError> {
        kprintln!(
            "  xhci        : {} vendor {:#06x} device {:#06x} rev {:#04x}",
            device.address,
            device.vendor,
            device.device,
            device.revision
        );

        // Ответы на обращения к памяти разрешаются **до** первого чтения
        // регистров, и это не порядок ради порядка. При сброшенном бите Memory
        // Space устройство просто не отзывается на своём окне: чтение возвращает
        // нули или единицы, и выглядит это как «контроллер сообщает версию
        // 0x0000» — то есть как неисправное железо, а не как забытый бит.
        //
        // Bus Master включается тем же движением, хотя кольца ещё не построены.
        // Опасности нет: первое, что делает драйвер с контроллером ниже, — это
        // остановка и сброс, а остановленный контроллер к памяти не обращается.
        //
        // SAFETY: регистр `Command` — часть конфигурационного пространства,
        // отображённого при переборе шины.
        unsafe { device.enable_bus_master() };

        let bar = device.memory_bar(0).ok_or(XhciError::NoBar)?;
        // SAFETY: контракт функции; BAR указывает на окно регистров контроллера,
        // которому нужна именно Device-семантика.
        let base = unsafe { map_bar(bar) }.map_err(XhciError::Map)?;
        kprintln!(
            "  xhci        : BAR0 {:?} -> {base:#018x}, command {:#06x}",
            bar,
            device.command()
        );

        // SAFETY: окно отображено, адрес получен от прошивки через BAR.
        // SAFETY: окно отображено, адрес получен от прошивки через BAR.
        let regs = unsafe { Registers::probe(base) };
        if regs.version < MIN_VERSION {
            return Err(XhciError::Version(regs.version));
        }
        kprintln!(
            "  xhci        : version {}.{:x}, {} slots, {} ports, {}-byte contexts, {} scratchpad, {}-bit addresses",
            regs.version >> 8,
            (regs.version >> 4) & 0xF,
            regs.max_slots,
            regs.max_ports,
            regs.context_size,
            regs.max_scratchpad,
            if regs.ac64 { 64 } else { 32 }
        );

        // Контроллер забирается у прошивки до всего остального, в том числе до
        // остановки и сброса: пока им владеет её обработчик SMM, он вправе
        // вмешаться в любое наше обращение.
        // SAFETY: окно регистров отображено и прочитано `probe`.
        unsafe { take_from_firmware(&regs) };

        let mut controller = Self {
            regs,
            dcbaa: dma::alloc(8 * (usize::from(SLOTS_WANTED) + 1))?,
            scratchpad: None,
            command: Ring::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?),
            events: EventRing::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?),
            erst: dma::alloc(16)?,
            devices: Vec::new(),
            events_seen: 0,
            event_floods: 0,
            transfer_errors: 0,
            device,
            index,
            services: 0,
            occupied: 0,
            last_error: None,
            failed_ports: Vec::new(),
            ports_changed: false,
            failed_identity: (0, 0),
            failed_slot: 0,
            connected: 0,
        };

        // Контроллер без 64-битной адресации видит только первые 4 ГиБ. Окно
        // DMA — один непрерывный кусок размером `DMA_SIZE`, и все кольца лежат в
        // нём, поэтому достаточно проверить, где оно может кончаться. Сказать это
        // словами дешевле, чем разбирать «команда не завершилась» по фотографии.
        if !controller.regs.ac64 {
            let lowest = controller
                .dcbaa
                .phys()
                .as_u64()
                .min(controller.erst.phys().as_u64());
            if lowest + crate::mm::DMA_SIZE as u64 > 1 << 32 {
                return Err(XhciError::AddressWidth(lowest));
            }
        }

        // SAFETY: окно регистров отображено, кольца выделены и обнулены.
        unsafe { controller.reset() }?;
        // SAFETY: см. выше.
        unsafe { controller.configure() }?;
        // SAFETY: см. выше; контроллер сброшен и настроен.
        unsafe { controller.start() }?;
        // Прерывания разрешаются последними: кольцо событий к этому моменту
        // существует и обслуживается, поэтому первое же прерывание найдёт всё
        // на месте. Отказ здесь не отменяет работу драйвера — он лишь оставляет
        // его на опросе, и это печатается.
        //
        // SAFETY: контроллер запущен, кольцо событий работает.
        unsafe { controller.enable_interrupts() };

        Ok(controller)
    }

    /// Остановить и сбросить контроллер.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    unsafe fn reset(&mut self) -> Result<(), XhciError> {
        // SAFETY: контракт функции.
        let command = unsafe { self.regs.read_op32(regs::OP_USBCMD) };
        // Остановка перед сбросом обязательна: сброс работающего контроллера
        // спецификацией объявлен неопределённым поведением, а прошивка почти
        // наверняка оставила его работающим — её собственный драйвер USB
        // пользовался клавиатурой в меню загрузки.
        // SAFETY: см. выше.
        unsafe {
            self.regs.write_op32(regs::OP_USBCMD, command & !regs::USBCMD_RUN);
        }

        let mut timeout = Timeout::new(RESET_TIMEOUT_MS);
        // SAFETY: см. выше.
        while unsafe { self.regs.read_op32(regs::OP_USBSTS) } & regs::USBSTS_HALTED == 0 {
            if timeout.expired() {
                return Err(XhciError::ResetTimeout);
            }
        }

        // SAFETY: контроллер остановлен.
        unsafe { self.regs.write_op32(regs::OP_USBCMD, regs::USBCMD_RESET) };

        // Сброс считается законченным, когда сброшены **оба** бита: `HCRST`
        // (контроллер отпустил сам сброс) и `CNR` (внутренняя инициализация
        // завершена). Проверять только первый — классическая ошибка: запись в
        // регистры между этими двумя моментами теряется без всяких признаков.
        let mut timeout = Timeout::new(RESET_TIMEOUT_MS);
        loop {
            // SAFETY: см. выше.
            let (command, status) = unsafe {
                (
                    self.regs.read_op32(regs::OP_USBCMD),
                    self.regs.read_op32(regs::OP_USBSTS),
                )
            };
            if command & regs::USBCMD_RESET == 0 && status & regs::USBSTS_NOT_READY == 0 {
                break;
            }
            if timeout.expired() {
                return Err(XhciError::ResetTimeout);
            }
        }
        Ok(())
    }

    /// Сообщить контроллеру все структуры: слоты, контексты, кольца.
    ///
    /// # Safety
    ///
    /// Контроллер должен быть сброшен и остановлен.
    unsafe fn configure(&mut self) -> Result<(), XhciError> {
        // Число слотов. Больше, чем поддерживает контроллер, просить нельзя.
        let slots = SLOTS_WANTED.min(self.regs.max_slots.max(1));
        // SAFETY: контракт функции.
        unsafe { self.regs.write_op32(regs::OP_CONFIG, u32::from(slots)) };

        // Буферы-черновики: память, которую контроллер использует для своих
        // внутренних нужд. Не выделить требуемое количество — значит получить
        // контроллер, который стартует и ведёт себя непредсказуемо.
        if self.regs.max_scratchpad > 0 {
            let count = usize::from(self.regs.max_scratchpad);
            let array = dma::alloc(count * 8)?;
            for index in 0..count {
                let buffer = dma::alloc(self.regs.page_size)?;
                // SAFETY: индекс внутри массива, выделенного под `count`
                // указателей; буфер только что выделен и обнулён.
                unsafe {
                    array
                        .as_ptr::<u64>()
                        .add(index)
                        .write_volatile(buffer.phys().as_u64());
                }
            }
            // Нулевой элемент массива контекстов по спецификации отведён под
            // адрес массива черновиков, а не под контекст устройства: слоты
            // нумеруются с единицы.
            // SAFETY: массив контекстов выделен под `slots + 1` элементов.
            unsafe { self.dcbaa.as_ptr::<u64>().write_volatile(array.phys().as_u64()) };
            self.scratchpad = Some(array);
        }

        // SAFETY: контракт функции; массив контекстов выделен и заполнен.
        unsafe { self.regs.write_op64(regs::OP_DCBAAP, self.dcbaa.phys().as_u64()) };

        // Кольцо команд. Бит `RCS` обязан совпадать с тем, каким кольцо помечает
        // свои дескрипторы, иначе контроллер сочтёт кольцо пустым и не выполнит
        // ни одной команды — молча.
        let crcr = self.command.phys()
            | if self.command.initial_cycle() { regs::CRCR_RING_CYCLE_STATE } else { 0 };
        // SAFETY: см. выше.
        unsafe { self.regs.write_op64(regs::OP_CRCR, crcr) };

        // Таблица сегментов кольца событий: у нас один сегмент.
        // SAFETY: буфер выделен под 16 байт — ровно одна запись таблицы.
        unsafe {
            self.erst.as_ptr::<u64>().write_volatile(self.events.phys());
            self.erst
                .as_ptr::<u32>()
                .add(2)
                .write_volatile(self.events.entries() as u32);
        }

        // Порядок трёх записей ниже задан спецификацией: размер таблицы, затем
        // позиция потребителя, затем адрес таблицы. Последняя запись и есть та,
        // которая вводит кольцо в работу.
        // SAFETY: контракт функции.
        unsafe {
            self.regs.write_interrupter32(0, regs::IR_ERSTSZ, 1);
            self.regs.write_interrupter64(0, regs::IR_ERDP, self.events.dequeue_phys());
            self.regs.write_interrupter64(0, regs::IR_ERSTBA, self.erst.phys().as_u64());
            // Прерывания от контроллера не разрешаются: события опрашиваются.
            // `IMOD` при этом не важен, но обнуляется, чтобы состояние регистра
            // не зависело от того, что оставила прошивка.
            self.regs.write_interrupter32(0, regs::IR_IMOD, 0);
        }
        Ok(())
    }

    /// Разрешить контроллеру работать.
    ///
    /// # Safety
    ///
    /// Все структуры должны быть уже сообщены (см. [`Controller::configure`]).
    unsafe fn start(&mut self) -> Result<(), XhciError> {
        // `HSEE` включается вместе с запуском: без него ошибка обращения
        // контроллера к памяти не будет видна нигде, кроме бита в `USBSTS`.
        // SAFETY: контракт функции.
        unsafe {
            self.regs
                .write_op32(regs::OP_USBCMD, regs::USBCMD_RUN | regs::USBCMD_HSEE);
        }

        let mut timeout = Timeout::new(RESET_TIMEOUT_MS);
        // SAFETY: см. выше.
        while unsafe { self.regs.read_op32(regs::OP_USBSTS) } & regs::USBSTS_HALTED != 0 {
            if timeout.expired() {
                return Err(XhciError::StartTimeout);
            }
        }

        // Пустая команда — самая дешёвая проверка того, что кольцо команд,
        // кольцо событий и дверной звонок согласованы между собой. Если здесь
        // ничего не приходит, дальше можно не идти: остальные команды устроены
        // так же, но их отказ выглядел бы как проблема с устройством.
        // SAFETY: контроллер работает, кольца сообщены.
        unsafe {
            self.command_execute(Trb {
                parameter: 0,
                status: 0,
                control: ring::TRB_NO_OP_COMMAND << ring::TRB_TYPE_SHIFT,
            })
        }?;
        Ok(())
    }

    /// Обновить позицию потребителя кольца событий.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    unsafe fn update_erdp(&mut self) {
        // Бит `EHB` сбрасывается записью единицы вместе с новым указателем: он
        // означает «драйвер разбирает события», и не сняв его, следующего
        // прерывания не будет. Прерывания мы не используем, но оставленный бит
        // мешает и опросу — контроллер считает, что драйвер ещё занят.
        let value = self.events.dequeue_phys() | regs::ERDP_EVENT_HANDLER_BUSY;
        // SAFETY: контракт функции.
        unsafe { self.regs.write_interrupter64(0, regs::IR_ERDP, value) };
    }

    /// Разобрать все накопившиеся события.
    ///
    /// `awaited` — физический адрес дескриптора, событие о котором нужно вернуть;
    /// всё остальное обрабатывается по дороге. Такое устройство неизбежно:
    /// события приходят в одно кольцо, и ожидая завершения команды, драйвер
    /// обязан не потерять отчёт клавиатуры, пришедший в тот же момент.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    unsafe fn drain_events(&mut self, awaited: Option<u64>) -> Option<Trb> {
        let mut result = None;
        let mut moved = false;
        // Предел на один проход. Кольцо конечно, и честный контроллер отдаст
        // не больше событий, чем в нём мест; но здесь единственный цикл во всём
        // драйвере, который не ограничен ничем, кроме доброй воли устройства, —
        // а поведение чужого контроллера это ровно то, чего мы не знаем. Без
        // предела отказ выглядит как молчаливое зависание загрузки, то есть
        // самый дорогой в диагностике вид отказа.
        let mut left = RING_ENTRIES * 2;

        while let Some(event) = self.events.pop() {
            self.events_seen += 1;
            moved = true;
            left -= 1;
            if left == 0 {
                self.event_floods += 1;
                break;
            }

            match event.kind() {
                ring::TRB_COMMAND_COMPLETION | ring::TRB_TRANSFER_EVENT => {
                    if awaited == Some(event.parameter) && result.is_none() {
                        result = Some(event);
                        continue;
                    }
                    if event.kind() == ring::TRB_TRANSFER_EVENT {
                        self.handle_transfer_event(&event);
                    }
                }
                // Изменение состояния порта: что-то воткнули или вынули.
                // Разбирать прямо здесь нельзя — перечисление длится сотни
                // миллисекунд, а мы внутри лока с запрещёнными прерываниями.
                // Поэтому только признак; работу делает задача (см.
                // [`poll_hotplug`]).
                ring::TRB_PORT_STATUS_CHANGE => self.ports_changed = true,
                _ => {}
            }
        }

        if moved {
            // SAFETY: контракт функции.
            unsafe { self.update_erdp() };
        }
        result
    }

    /// Отправить команду и дождаться её завершения.
    ///
    /// # Safety
    ///
    /// Контроллер должен работать, а кольцо команд — быть ему сообщено.
    unsafe fn command_execute(&mut self, trb: Trb) -> Result<Trb, XhciError> {
        let kind = trb.kind();
        let addr = self.command.push(trb);
        // SAFETY: дескриптор записан в кольцо целиком до звонка; слот 0 и цель 0
        // — это кольцо команд.
        unsafe { self.regs.ring_doorbell(0, 0) };

        let mut timeout = Timeout::new(COMMAND_TIMEOUT_MS);
        loop {
            // SAFETY: контракт функции.
            if let Some(event) = unsafe { self.drain_events(Some(addr)) } {
                if event.is_success() {
                    return Ok(event);
                }
                return Err(XhciError::CommandFailed {
                    command: kind,
                    code: event.completion_code(),
                });
            }
            if timeout.expired() {
                return Err(XhciError::CommandTimeout(kind));
            }
        }
    }

    /// Найти следующий порт с подключённым устройством, начиная с `from`.
    ///
    /// Начало перебора — параметр, а не единица: перечисление устройств идёт по
    /// портам подряд, и без него поиск после первого найденного возвращал бы его
    /// же вечно.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    unsafe fn find_device_port(&mut self, from: u8) -> Option<(u8, u32)> {
        for port in from.max(1)..=self.regs.max_ports {
            // SAFETY: номер порта в пределах, сообщённых контроллером.
            let status = unsafe { self.regs.read_portsc(port) };
            if status & regs::PORTSC_CONNECTED == 0 {
                continue;
            }
            let speed = (status >> regs::PORTSC_SPEED_SHIFT) & regs::PORTSC_SPEED_MASK;
            return Some((port, speed));
        }
        None
    }

    /// Сбросить порт и дождаться, пока он заработает.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    ///
    /// `force` (14.12) — сбрасывать и порт SuperSpeed, уже включённый
    /// контроллером: повторная попытка подъёма (горячий сброс) после отказа.
    unsafe fn reset_port(&mut self, port: u8, force: bool) -> Result<u32, XhciError> {
        // SAFETY: номер порта проверен вызывающим.
        let status = unsafe { self.regs.read_portsc(port) };

        // Питание подаётся, если его нет: без него устройство не ответит, а
        // признак подключения при этом может уже стоять.
        if status & regs::PORTSC_POWER == 0 {
            // SAFETY: см. выше. Из прочитанного значения вычищаются все
            // RW1C-биты — иначе обратная запись сбросила бы признаки, которых мы
            // ещё не разобрали, и, что хуже, выключила бы порт (бит `PED` тоже
            // RW1C).
            unsafe {
                self.regs.write_portsc(
                    port,
                    (status & !regs::PORTSC_RW1C_MASK) | regs::PORTSC_POWER,
                );
            }
            sleep_ms(PORT_RECOVERY_MS);
        }

        // SAFETY: см. выше.
        let status = unsafe { self.regs.read_portsc(port) };
        let speed = (status >> regs::PORTSC_SPEED_SHIFT) & regs::PORTSC_SPEED_MASK;
        if status & regs::PORTSC_ENABLED != 0 && speed >= regs::SPEED_SUPER && !force {
            // SuperSpeed: обучение линии контроллер проводит сам, порт включается
            // без участия драйвера, и сброс здесь только сломал бы уже
            // установленное соединение. Признак подключения снимается и
            // здесь (03.12): иначе следующая сверка приняла бы его за
            // переткнутое устройство.
            // SAFETY: см. выше.
            unsafe {
                self.regs.write_portsc(port, (status & !regs::PORTSC_RW1C_MASK) | (status & regs::PORTSC_CONNECT_CHANGE));
            }
            return Ok(speed);
        }

        // А вот включённый порт USB 2 сбрасывать **обязательно**, и это стоило
        // отдельного вечера. Прошивка пользуется клавиатурой в своём загрузочном
        // меню и оставляет её адресованной; сброс контроллера (`HCRST`) обнуляет
        // состояние **контроллера**, но не устройства. Пропустив сброс порта, мы
        // выдаём устройству новый адрес командой `Address Device`, а оно
        // продолжает слушать прежний — и молчит. Выглядит это как «управляющая
        // передача не завершилась за 500 мс» на исправном устройстве, причём
        // через раз: смотря трогала ли прошивка эту клавиатуру в этот раз.
        //
        // Сброс порта — единственное, что возвращает устройство USB 2 в
        // состояние Default с адресом 0.
        //
        // Но сбрасывать порт, который сбрасывается прямо сейчас, бесполезно:
        // такой запрос вправе пропасть (см. [`PORT_DEBOUNCE_MS`]). Поэтому
        // сначала дожидаемся чужого сброса, затем выдерживаем дебаунс — и
        // только потом просим свой.
        let mut settle = Timeout::new(PORT_RESET_TIMEOUT_MS);
        loop {
            // SAFETY: см. выше.
            let status = unsafe { self.regs.read_portsc(port) };
            if status & regs::PORTSC_RESET == 0 || settle.expired() {
                break;
            }
        }
        sleep_ms(PORT_DEBOUNCE_MS);
        // Значение, прочитанное до пауз, устарело: за это время порт мог
        // закончить чужой сброс и сменить и скорость, и признаки изменений.
        // SAFETY: см. выше.
        let status = unsafe { self.regs.read_portsc(port) };

        // SAFETY: см. выше; вместе со сбросом снимаем признак изменения
        // подключения — он уже разобран, и оставлять его незачем.
        unsafe {
            self.regs.write_portsc(
                port,
                (status & !regs::PORTSC_RW1C_MASK)
                    | regs::PORTSC_RESET
                    | regs::PORTSC_CONNECT_CHANGE,
            );
        }

        let mut timeout = Timeout::new(PORT_RESET_TIMEOUT_MS);
        loop {
            // SAFETY: см. выше.
            let status = unsafe { self.regs.read_portsc(port) };
            if status & regs::PORTSC_RESET_CHANGE != 0 && status & regs::PORTSC_ENABLED != 0 {
                // Признак завершения сброса снимается явно, иначе он останется
                // стоять и следующий сброс будет неотличим от этого.
                // SAFETY: см. выше.
                // `CSC` - here as well (03.12): QEMU ignores the change bits
                // of a write that starts a reset, so the one written with
                // `PR` above stayed, and the first rescan took every device
                // found at boot for a replugged one.
                unsafe {
                    self.regs.write_portsc(
                        port,
                        (status & !regs::PORTSC_RW1C_MASK)
                            | regs::PORTSC_RESET_CHANGE
                            | (status & regs::PORTSC_CONNECT_CHANGE),
                    );
                }
                sleep_ms(PORT_RECOVERY_MS);
                return Ok((status >> regs::PORTSC_SPEED_SHIFT) & regs::PORTSC_SPEED_MASK);
            }
            if timeout.expired() {
                return Err(XhciError::PortResetTimeout(port));
            }
        }
    }

    /// Перечислить корневые порты и подключить всё, что понимает boot-протокол.
    ///
    /// Отказ на одном порте не прекращает перебор: мышь не должна пропадать
    /// оттого, что на соседнем порту висит устройство неизвестного класса.
    /// Возвращает набор поднятых источников ввода.
    ///
    /// # Safety
    ///
    /// Контроллер должен работать.
    pub unsafe fn attach_devices(&mut self) -> (bool, bool) {
        // Карта занятых портов — одной строкой, до первой попытки с ними
        // что-нибудь сделать. Без неё «перечисление ничего не нашло» и
        // «перечисление не дошло до первого порта» выглядят одинаково: молчание.
        // На чужой машине с четырнадцатью портами это первое, что хочется
        // знать, и стоит оно одного чтения на порт.
        // SAFETY: контракт функции.
        let connected = unsafe { self.connected_mask() };
        kprintln!(
            "  usb         : {} root port(s), connected mask {connected:#010x}",
            self.regs.max_ports
        );

        // SAFETY: см. выше.
        unsafe { self.attach_missing() }
    }

    /// Снять признаки изменений у всех корневых портов (03.12) и вернуть
    /// порты, где устройство переткнули: признак подключения сменился, а
    /// устройство на месте — и порт обслуживается устройством из списка.
    ///
    /// Признак сброса (`PRC`) не трогается у порта, который сейчас
    /// сбрасывается: его ждёт [`Controller::reset_port`].
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено; вызов из задачи.
    unsafe fn acknowledge_port_changes(&mut self) -> u32 {
        let changes = regs::PORTSC_RW1C_MASK & !regs::PORTSC_ENABLED;
        let mut replugged = 0u32;
        for port in 1..=self.regs.max_ports.min(32) {
            // SAFETY: номер порта в пределах, сообщённых контроллером.
            let status = unsafe { self.regs.read_portsc(port) };
            let mut pending = status & changes;
            if status & regs::PORTSC_RESET != 0 {
                pending &= !regs::PORTSC_RESET_CHANGE;
            }
            if pending == 0 {
                continue;
            }
            if pending & regs::PORTSC_CONNECT_CHANGE != 0
                && status & regs::PORTSC_CONNECTED != 0
                && self.devices.iter().any(|device| device.port == port)
            {
                // 14.12, как Linux (`hub_port_connect_change`, «Try to
                // resuscitate an existing device»): `CSC` при подключённом
                // и **включённом** порте USB 2 — не переподключение.
                // Настоящее отключение выключает порт (PED = 0), и новое
                // устройство остаётся выключенным до нашего сброса. Раньше
                // такой ложный `CSC` отбирал слот у работающего устройства.
                // У SuperSpeed порт включает сам контроллер — там верить `CSC`.
                let speed = (status >> regs::PORTSC_SPEED_SHIFT) & regs::PORTSC_SPEED_MASK;
                if status & regs::PORTSC_ENABLED != 0 && speed < regs::SPEED_SUPER {
                    kprintln!("  usb         : root port {port}: connect change on a working device ignored (port still enabled, PORTSC {status:#010x})");
                } else {
                    replugged |= 1 << (port - 1);
                }
            }
            // SAFETY: см. выше; пишутся единицы только в признаки изменений,
            // `PED` (тоже RW1C) вычищен — иначе запись выключила бы порт.
            unsafe { self.regs.write_portsc(port, (status & !regs::PORTSC_RW1C_MASK) | pending) };
        }
        replugged
    }

    /// Битовая карта занятых портов: по биту на порт, начиная с первого.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    unsafe fn connected_mask(&mut self) -> u32 {
        let mut connected = 0u32;
        for port in 1..=self.regs.max_ports.min(32) {
            // SAFETY: номер порта в пределах, сообщённых контроллером.
            if unsafe { self.regs.read_portsc(port) } & regs::PORTSC_CONNECTED != 0 {
                connected |= 1 << (port - 1);
            }
        }
        self.connected = connected;
        self.occupied = connected.count_ones() as usize;
        connected
    }

    /// Поднять всё, что занимает порт и ещё не обслуживается.
    ///
    /// Возвращает, появились ли клавиатура и указатель — **среди новых**.
    ///
    /// # Safety
    ///
    /// Контроллер должен работать.
    unsafe fn attach_missing(&mut self) -> (bool, bool) {
        let (mut keyboard, mut mouse) = (false, false);
        let mut next = 1u8;

        while next <= self.regs.max_ports {
            // SAFETY: контракт функции.
            let Some((port, _)) = (unsafe { self.find_device_port(next) }) else {
                break;
            };
            next = port.saturating_add(1);

            // Порт, который уже обслуживается, трогать нельзя: повторный сброс
            // отобрал бы у работающего устройства адрес.
            if self.devices.iter().any(|device| device.port == port) {
                continue;
            }
            // Порт, где подъём уже не удался, ждёт своего срока.
            let now = crate::time::uptime_ms();
            let tries = match self.failed_ports.iter().find(|(p, _, _)| *p == port) {
                Some((_, retry_at, _)) if now < *retry_at => continue,
                Some((_, _, tries)) => *tries,
                None => 0,
            };

            // SAFETY: см. выше.
            match unsafe { self.attach_one(port) } {
                Ok((k, m)) => {
                    keyboard |= k;
                    mouse |= m;
                    self.failed_ports.retain(|(p, _, _)| *p != port);
                }
                Err((_, XhciError::NoDevice)) => {
                    // Ушло во время подъёма (дебаунс увидел отключение): не
                    // отказ и не новость.
                    kprintln!("  usb         : root port {port}: the device left before it was brought up");
                    self.failed_identity = (0, 0);
                }
                Err((stage, err)) => {
                    // Пауза растёт: 2, 4, 8 … до минуты. Устройство, для
                    // которого нет драйвера (14.12: камера, сканер отпечатков,
                    // Bluetooth Intel на P52), не повторяется вовсе — до
                    // следующего подключения: каждая попытка сбрасывала бы
                    // порт ради того же ответа.
                    let tries = tries.saturating_add(1);
                    let unsupported = failure_kind(&err) == "unsupported";
                    let pause = (2000u64 << tries.min(5)).min(60_000);
                    if unsupported {
                        kprintln!("  usb         : port {port} failed while {stage}: {err} (no retry until it is replugged)");
                    } else {
                        kprintln!("  usb         : port {port} failed while {stage}: {err} (try {tries}, next in {pause} ms)");
                    }
                    let pause = if unsupported { u64::MAX - now } else { pause };
                    if tries == 1 {
                        // Once per plug: the retries of a device that never
                        // comes up (15.11, B840) are not news.
                        super::events::record(
                            super::events::Change::Failed,
                            "xhci",
                            failure_kind(&err),
                            core::mem::take(&mut self.failed_identity),
                            alloc::format!("root port {port}"),
                            alloc::format!("{stage}: {err}"),
                        );
                    }
                    self.last_error = Some((port, stage, err));
                    self.failed_ports.retain(|(p, _, _)| *p != port);
                    self.failed_ports.push((port, now + pause, tries));
                }
            }
        }

        (keyboard, mouse)
    }

    /// Перечислить порты заново: поднять появившиеся устройства и забыть
    /// исчезнувшие.
    ///
    /// Возвращает, изменился ли состав.
    ///
    /// # Почему это делает задача, а не обработчик события
    ///
    /// Потому что перечисление — это сбросы портов и управляющие передачи, то
    /// есть сотни миллисекунд ожиданий. Обработчик исполняется с запрещёнными
    /// прерываниями, и на это время остановились бы и часы, и планировщик —
    /// включая тот самый таймер, по которому ожидания и отсчитываются.
    ///
    /// # Safety
    ///
    /// Контроллер должен работать, и вызывать это можно только из задачи.
    pub unsafe fn rescan(&mut self) -> bool {
        self.ports_changed = false;
        let before = self.devices.len();

        // Признаки изменений портов снимаются здесь, все до одного (03.12).
        // Событие Port Status Change контроллер шлёт, когда признак
        // **взводится**; оставленный взведённым (раньше `CSC` снимался только
        // сбросом порта при подъёме, то есть у вынутого устройства — никогда)
        // означал, что следующее подключение к этому порту приходило без
        // события и ждало сверки маски по часам.
        // SAFETY: контракт функции.
        let replugged = unsafe { self.acknowledge_port_changes() };
        // SAFETY: контракт функции.
        let connected = unsafe { self.connected_mask() };
        // Вынутое устройство прощено: вставят снова — попробуем сразу.
        self.failed_ports.retain(|(port, _, _)| connected & 1u32.checked_shl(u32::from(*port) - 1).unwrap_or(0) != 0);

        // Сначала — исчезнувшие: их слоты нужны тем, кто пришёл на их место.
        // Вместе с хабом уходит всё, что за ним: у таких устройств тот же
        // корневой порт. Переткнутое между двумя сверками (маска та же, а
        // `CSC` взведён) — тоже исчезнувшее: на порту уже другое устройство.
        let mut index = 0;
        let mut gone = false;
        while index < self.devices.len() {
            let port = self.devices[index].port;
            let bit = 1u32 << (port - 1);
            if connected & bit != 0 && replugged & bit == 0 {
                index += 1;
                continue;
            }
            let slot = self.devices[index].slot;
            if connected & bit == 0 {
                kprintln!("  usb         : device on root port {port} is gone, freeing slot {slot}");
            } else {
                kprintln!("  usb         : device on root port {port} was replugged, freeing slot {slot}");
            }
            // SAFETY: устройства на этом порту больше нет.
            unsafe { self.forget(index) };
            gone = true;
        }

        // SAFETY: см. выше.
        let (mut keyboard, mut mouse) = unsafe { self.attach_missing() };
        // Хабы, приславшие карту изменений: их порты сверяются по одному.
        // SAFETY: см. выше.
        let (k, m, hubs_changed) = unsafe { self.scan_changed_hubs() };
        keyboard |= k;
        mouse |= m;
        if keyboard || mouse {
            let sources = input::sources();
            input::set_sources(input::Sources {
                keyboard: sources.keyboard || keyboard,
                mouse: sources.mouse || mouse,
                ..sources
            });
        }

        gone || hubs_changed || before != self.devices.len()
    }

    /// Забыть устройство: освободить слот и вернуть память.
    ///
    /// # Safety
    ///
    /// Устройства с этим индексом больше нет на шине (или его подъём не
    /// удался); дверной звонок ему больше не звонит.
    unsafe fn forget(&mut self, index: usize) {
        let slot = self.devices[index].slot;
        // The bus event goes out after the slot and the memory are given
        // back: whoever reads the counter then sees the device fully gone.
        let gone = {
            let device = &self.devices[index];
            (device.kind(), device.identity, device.place.name(device.port))
        };
        let handle = UsbHandle { controller: self.index, serial: self.devices[index].serial };
        if self.devices[index].storage.is_some() {
            super::storage::gone(super::storage::StorageHandle::Xhci(handle));
        }
        if self.devices[index].net.is_some() {
            super::net::gone(handle);
        }
        // SAFETY: контракт функции.
        unsafe { self.release_slot(slot) };
        let device = self.devices.remove(index);
        // SAFETY: см. `free_device`.
        unsafe { free_device(&device) };
        super::events::record(super::events::Change::Gone, "xhci", gone.0, gone.1, gone.2, alloc::string::String::new());
    }

    /// Забыть устройство на порту `port` хаба `hub` и всё, что за ним.
    ///
    /// # Safety
    ///
    /// См. [`Controller::forget`].
    unsafe fn forget_subtree(&mut self, hub: u8, port: u8) {
        let mut doomed: Vec<u8> = self
            .devices
            .iter()
            .filter(|d| d.place.parent == hub && d.place.hub_port == port)
            .map(|d| d.slot)
            .collect();
        // Потомки — до неподвижной точки: хабов подряд не больше трёх.
        let mut at = 0;
        while at < doomed.len() {
            let parent = doomed[at];
            for device in &self.devices {
                if device.place.parent == parent && !doomed.contains(&device.slot) {
                    doomed.push(device.slot);
                }
            }
            at += 1;
        }
        for slot in doomed {
            if let Some(index) = self.devices.iter().position(|d| d.slot == slot) {
                kprintln!("  usb         : hub {hub} port {port}: slot {slot} is gone");
                // SAFETY: контракт функции.
                unsafe { self.forget(index) };
            }
        }
    }

    /// Вернуть слот контроллеру и убрать его из массива контекстов.
    ///
    /// Память под кольца и контексты при этом не освобождается: окно DMA у
    /// ядра пока одностороннее — выделять умеет, возвращать нет. Устройство,
    /// воткнутое и вынутое сто раз, исчерпает его; это названо вслух, а не
    /// обойдено молча, и лечится общим освобождением DMA, а не здесь.
    ///
    /// # Safety
    ///
    /// Слот должен принадлежать устройству, которого больше нет на шине.
    unsafe fn release_slot(&mut self, slot: u8) {
        // SAFETY: контракт функции; команда освобождает слот у контроллера.
        let result = unsafe {
            self.command_execute(Trb {
                parameter: 0,
                status: 0,
                control: (ring::TRB_DISABLE_SLOT << ring::TRB_TYPE_SHIFT)
                    | (u32::from(slot) << 24),
            })
        };
        if let Err(err) = result {
            kprintln!("  usb         : freeing slot {slot} failed: {err}");
        }
        // Ссылка на контекст убирается в любом случае: слот, о котором
        // контроллер продолжает читать контекст выброшенного устройства, —
        // это чтение памяти, которую ядро вправе раздать заново.
        // SAFETY: слот в пределах массива, выделенного под `SLOTS_WANTED + 1`.
        unsafe {
            self.dcbaa.as_ptr::<u64>().add(usize::from(slot)).write_volatile(0);
        }
    }

    /// Подключить устройство на корневом порту.
    ///
    /// Возвращает, появились ли клавиатура и указатель — за хабом их может
    /// оказаться несколько, — либо шаг, на котором всё остановилось, вместе с
    /// ошибкой. Шаг возвращается наружу, а не только печатается, потому что на
    /// машине без последовательного порта печать некуда девать — а разница
    /// между «не ответило на сброс» и «не отдало дескриптор» решает, куда
    /// смотреть дальше.
    ///
    /// # Safety
    ///
    /// Контроллер должен работать, а порт — иметь подключённое устройство.
    unsafe fn attach_one(&mut self, port: u8) -> Result<(bool, bool), (Stage, XhciError)> {
        // Строка **до** сброса, а не после. Сброс порта — первое, что драйвер
        // делает с чужим устройством, и первое, что на чужой машине может не
        // вернуться; отчёт после него сообщает об успехе, а нужен признак
        // попытки. Разница между «не дошли до порта» и «застряли на порте»
        // стоит одной строки.
        kprintln!("  usb         : root port {port} occupied, resetting");
        self.failed_identity = (0, 0);
        // Дебаунс (14.12, Linux `hub_port_debounce`): подключение должно
        // простоять 100 мс без `CSC`, прежде чем порт сбрасывают. Дешёвые
        // приёмники «дребезжат» контактом сразу после вставки.
        // SAFETY: контракт функции.
        unsafe { self.debounce_port(port) }.map_err(|err| (Stage::Reset, err))?;

        // До [`ATTACH_TRIES`] попыток, как `hub_port_connect` у Linux: между
        // ними слот уже возвращён (Disable Slot — в `attach_device`), порт
        // выключается, пауза, новый сброс. Со второй попытки адрес выдаётся
        // в два шага (BSR=1, см. `address_two_step`). «Не опознано» — только
        // когда не вышло ни разу: решает вызывающий.
        let mut last = (Stage::Reset, XhciError::NoDevice);
        for attempt in 1..=ATTACH_TRIES {
            if attempt > 1 {
                // SAFETY: см. выше.
                unsafe { self.disable_port(port) };
                sleep_ms(ATTACH_RETRY_MS);
                // SAFETY: см. выше.
                if unsafe { self.regs.read_portsc(port) } & regs::PORTSC_CONNECTED == 0 {
                    kprintln!("  usb         : root port {port}: the device left between attempts");
                    return Err((Stage::Reset, XhciError::NoDevice));
                }
            }
            // SAFETY: см. выше.
            let before = unsafe { self.regs.read_portsc(port) };
            // SAFETY: см. выше.
            let reset = unsafe { self.reset_port(port, attempt > 1) };
            // SAFETY: см. выше.
            let after = unsafe { self.regs.read_portsc(port) };
            let speed = (after >> regs::PORTSC_SPEED_SHIFT) & regs::PORTSC_SPEED_MASK;
            let two_step = attempt > 1;
            self.failed_slot = 0;
            let result = match reset {
                Ok(speed) => {
                    kprintln!(
                        "  usb         : device on root port {port}, {}{}",
                        regs::speed_name(speed),
                        if two_step { ", two-step addressing (BSR=1)" } else { "" }
                    );
                    // SAFETY: порт сброшен.
                    unsafe { self.attach_device(port, Place::default(), speed, two_step) }
                }
                Err(err) => Err((Stage::Reset, err)),
            };
            match result {
                Ok(found) => {
                    if attempt > 1 {
                        kprintln!("  usb         : root port {port} came up on attempt {attempt} of {ATTACH_TRIES}");
                    }
                    return Ok(found);
                }
                Err((stage, err)) => {
                    let (vendor, product) = self.failed_identity;
                    let line = alloc::format!(
                        "root port {port} attempt {attempt}/{ATTACH_TRIES} failed while {stage}: {err}; {vendor:04x}:{product:04x}, speed {}, PORTSC {before:#010x} before reset, {after:#010x} after, slot {}",
                        regs::speed_name(speed),
                        self.failed_slot,
                    );
                    kprintln!("  usb         : {line}");
                    super::events::note_failure(line);
                    last = (stage, err);
                    if !retriable(&err) {
                        break;
                    }
                }
            }
        }
        Err(last)
    }

    /// Дождаться, пока подключение на порту устоится (14.12, как
    /// `hub_port_debounce` у Linux): [`DEBOUNCE_STABLE_MS`] подряд без `CSC`
    /// и без смены признака подключения, не дольше [`DEBOUNCE_TIMEOUT_MS`].
    /// Возвращает `PORTSC`; устройство ушло — [`XhciError::NoDevice`].
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    unsafe fn debounce_port(&mut self, port: u8) -> Result<u32, XhciError> {
        let mut stable = 0u64;
        let mut waited = 0u64;
        // SAFETY: контракт функции.
        let mut connection = unsafe { self.regs.read_portsc(port) } & regs::PORTSC_CONNECTED;
        loop {
            // SAFETY: см. выше.
            let status = unsafe { self.regs.read_portsc(port) };
            let changed = status & regs::PORTSC_CONNECT_CHANGE != 0;
            if changed {
                // SAFETY: см. выше; пишется единица только в `CSC`.
                unsafe {
                    self.regs.write_portsc(port, (status & !regs::PORTSC_RW1C_MASK) | regs::PORTSC_CONNECT_CHANGE);
                }
            }
            if !changed && status & regs::PORTSC_CONNECTED == connection {
                stable += DEBOUNCE_STEP_MS;
                if stable >= DEBOUNCE_STABLE_MS {
                    if connection == 0 {
                        return Err(XhciError::NoDevice);
                    }
                    if waited > DEBOUNCE_STABLE_MS {
                        kprintln!("  usb         : root port {port}: connection settled after {waited} ms");
                    }
                    return Ok(status);
                }
            } else {
                stable = 0;
                connection = status & regs::PORTSC_CONNECTED;
            }
            if waited >= DEBOUNCE_TIMEOUT_MS {
                return Err(XhciError::Unstable(port));
            }
            sleep_ms(DEBOUNCE_STEP_MS);
            waited += DEBOUNCE_STEP_MS;
        }
    }

    /// Выключить порт перед повторной попыткой (14.12): запись единицы в
    /// `PED`. Порт SuperSpeed не трогается — выключенный, он выходит только
    /// через смену состояния линии; ему достаточно горячего сброса.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено; слот устройства уже возвращён.
    unsafe fn disable_port(&mut self, port: u8) {
        // SAFETY: контракт функции.
        let status = unsafe { self.regs.read_portsc(port) };
        let speed = (status >> regs::PORTSC_SPEED_SHIFT) & regs::PORTSC_SPEED_MASK;
        if status & regs::PORTSC_ENABLED == 0 || speed >= regs::SPEED_SUPER {
            return;
        }
        // SAFETY: см. выше; `PED` — RW1C, единица выключает порт.
        unsafe { self.regs.write_portsc(port, (status & !regs::PORTSC_RW1C_MASK) | regs::PORTSC_ENABLED) };
    }

    /// Подключить одно устройство: слот, адрес, дескрипторы, конфигурация. Хаб
    /// после подъёма сразу проходится по портам.
    ///
    /// # Safety
    ///
    /// Контроллер должен работать, порт (корневой или хаба) — сброшен и
    /// разрешён.
    ///
    /// `two_step` (14.12) — выдавать адрес в два шага (BSR=1, дескриптор,
    /// Evaluate Context, BSR=0): так Linux поднимает устройства, которые на
    /// прямой `Address Device` отвечают ошибкой транзакции.
    unsafe fn attach_device(
        &mut self,
        port: u8,
        place: Place,
        speed: u32,
        two_step: bool,
    ) -> Result<(bool, bool), (Stage, XhciError)> {
        // SAFETY: контракт функции.
        let event = unsafe {
            self.command_execute(Trb {
                parameter: 0,
                status: 0,
                control: ring::TRB_ENABLE_SLOT << ring::TRB_TYPE_SHIFT,
            })
        }
        .map_err(|err| (Stage::Address, err))?;
        let slot = event.slot_id();
        self.failed_slot = slot;

        let allocate = |bytes| dma::alloc(bytes).map_err(|err| (Stage::Address, err.into()));
        let buffers = (|| -> Result<(DmaBuffer, DmaBuffer, Ring, Ring, DmaBuffer), (Stage, XhciError)> {
            Ok((
                allocate(self.regs.context_size * 32)?,
                allocate(self.regs.context_size * 33)?,
                Ring::new(allocate(RING_ENTRIES * ring::TRB_LEN)?),
                Ring::new(allocate(RING_ENTRIES * ring::TRB_LEN)?),
                allocate(PAGE_SIZE)?,
            ))
        })();
        let (context, input, ep0, interrupt, report) = match buffers {
            Ok(buffers) => buffers,
            Err(failure) => {
                // 14.12: слот не теряется и при нехватке памяти (повторные
                // попытки выделяют его заново). Выделенное до отказа не
                // возвращается — окно DMA почти исчерпано, и это мелочь.
                // SAFETY: слот выдан только что, контекст ему не сообщён.
                unsafe { self.release_slot(slot) };
                return Err(failure);
            }
        };

        // Массив контекстов: контроллер узнаёт из него, где лежит состояние
        // устройства этого слота.
        // SAFETY: слот выдан контроллером и не превышает числа слотов, под
        // которое выделен массив.
        unsafe {
            self.dcbaa
                .as_ptr::<u64>()
                .add(usize::from(slot))
                .write_volatile(context.phys().as_u64());
        }

        let mut device = Device {
            slot,
            port,
            place,
            speed,
            hub: None,
            storage: None,
            net: None,
            extra: Vec::new(),
            serial: SERIALS.fetch_add(1, Ordering::Relaxed),
            context,
            input,
            ep0,
            interrupt,
            interrupt_target: 0,
            report,
            report_len: REPORT_LEN as u16,
            reader: None,
            queued: false,
            identity: (0, 0),
            described_by: 0,
            interface: (0, 0),
            out: None,
            max_packet0: regs::default_max_packet_size(speed),
        };

        // SAFETY: контракт функции; контексты выделены и обнулены.
        match unsafe { self.bring_up(&mut device, two_step) } {
            Ok(_) => {}
            Err(failure) => {
                // Слот возвращается и при отказе: за хабом устройств бывает
                // больше, чем при одном корневом порте, и потерянные слоты
                // кончились бы.
                if device.identity != (0, 0) {
                    self.failed_identity = device.identity;
                }
                // SAFETY: устройство не в списке, звонков ему не будет.
                unsafe {
                    self.release_slot(slot);
                    free_device(&device);
                }
                return Err(failure);
            }
        }

        let is_hub = device.hub.is_some();
        if device.storage.is_some() {
            // Опрос накопителя и монтирование — после возврата контроллеров в
            // список: команды SCSI идут тем же путём, что и чтение во время
            // работы, а он ищет контроллер там.
            super::storage::arrived(super::storage::StorageHandle::Xhci(StorageHandle { controller: self.index, serial: device.serial }));
        }
        if let Some(net) = &device.net {
            super::net::arrived(
                UsbHandle { controller: self.index, serial: device.serial },
                net.found.protocol,
                net.found.control,
                net.found.mac_string,
            );
        }
        let (kind, identity, place) = (device.kind(), device.identity, device.place.name(port));
        self.devices.push(device);
        super::events::record(super::events::Change::Arrived, "xhci", kind, identity, place, alloc::string::String::new());
        // SAFETY: устройство настроено, кольцо точки прерываний готово.
        unsafe { self.queue_reports() };
        if is_hub {
            // SAFETY: хаб поднят и стоит в списке устройств.
            let (keyboard, mouse, _) = unsafe { self.scan_hub(slot) };
            return Ok((keyboard, mouse));
        }
        // A combo reader (03.12) is a keyboard and a pointer at once, so the
        // answer is asked of the readers, not of one protocol byte.
        let has = |want: u8| self.find(slot).is_some_and(|d| d.has(want));
        Ok((has(usb::PROTOCOL_KEYBOARD), has(usb::PROTOCOL_MOUSE)))
    }

    /// Адрес, дескрипторы и конфигурация — как хаба или как HID. Возвращает
    /// протокол HID (у хаба — ноль).
    ///
    /// # Safety
    ///
    /// См. [`Controller::attach_device`]; слот выделен.
    unsafe fn bring_up(&mut self, device: &mut Device, two_step: bool) -> Result<u8, (Stage, XhciError)> {
        let (slot, speed) = (device.slot, device.speed);
        if take_fault() {
            kprintln!("  usb         : slot {slot}: test fault injected (usb fault), Address Device reported as failed");
            return Err((
                Stage::Address,
                XhciError::CommandFailed { command: ring::TRB_ADDRESS_DEVICE, code: 4 },
            ));
        }
        if two_step {
            // SAFETY: контракт функции; контексты выделены и обнулены.
            unsafe { self.address_two_step(device) }.map_err(|err| (Stage::Address, err))?;
        } else {
            let packet = regs::default_max_packet_size(speed);
            // SAFETY: контракт функции; контексты выделены и обнулены.
            unsafe { self.address_device(device, speed, false, packet) }.map_err(|err| (Stage::Address, err))?;
        }
        // SET_ADDRESS settle (14.12, как Linux `hub_set_address`).
        sleep_ms(SET_ADDRESS_SETTLE_MS);
        kprintln!("  usb         : slot {slot} addressed");

        // SAFETY: устройство отвечает на управляющей точке.
        let (found, others) = match unsafe { self.describe_device(device, speed) }
            .map_err(|err| (Stage::Describe, err))?
        {
            Described::Hid(found, others) => (found, others),
            Described::Hub(hub) => {
                // SAFETY: см. выше.
                unsafe { self.bring_up_hub(device, &hub) }.map_err(|err| (Stage::Configure, err))?;
                return Ok(0);
            }
            Described::Storage(found) => {
                // SAFETY: см. выше.
                unsafe { self.bring_up_storage(device, &found) }
                    .map_err(|err| (Stage::Configure, err))?;
                return Ok(0);
            }
            Described::Net(found) => {
                // SAFETY: см. выше.
                unsafe { self.bring_up_net(device, &found) }.map_err(|err| (Stage::Configure, err))?;
                return Ok(0);
            }
            Described::Xbox(found) => {
                // SAFETY: см. выше.
                unsafe { self.bring_up_xbox(device, &found) }.map_err(|err| (Stage::Configure, err))?;
                return Ok(0);
            }
        };
        let micros = interval_micros(endpoint_interval(speed, found.interval));
        kprintln!(
            "  usb         : HID interface {}, endpoint {} IN, {}-byte reports every {}.{:03} ms{}",
            found.interface,
            found.endpoint,
            found.max_packet_size,
            micros / 1000,
            micros % 1000,
            if found.boot { ", boot protocol offered" } else { "" }
        );

        device.report_len = found.max_packet_size.min(PAGE_SIZE as u16);
        device.described_by = found.report_len;
        device.interface = (found.interface, found.interfaces);
        // SAFETY: см. выше.
        unsafe {
            self.configure_endpoint(
                device,
                found.endpoint,
                found.interval,
                found.max_packet_size,
                None,
            )
        }
        .map_err(|err| (Stage::Configure, err))?;
        // SAFETY: см. выше.
        // An interface the kernel cannot read (03.12: a vendor HID interface
        // first, as on some gaming keyboards and Corsair/Razer mice) no
        // longer sinks the device: the configuration is already set, and the
        // other interfaces are tried. Its endpoint stays configured but is
        // never asked for reports.
        let reader = match unsafe { self.enable_reports(device, &found) } {
            Ok(mut reader) => {
                reader.identify(device.identity.0, device.identity.1);
                kprintln!("  usb         : slot {slot} is a {}", reader.name());
                Some(reader)
            }
            Err(XhciError::UnknownHid) if !others.is_empty() => {
                kprintln!(
                    "  usb         : slot {slot} interface {} is nothing the kernel can read; trying the other {}",
                    found.interface,
                    others.len()
                );
                None
            }
            Err(err) => return Err((Stage::Enable, err)),
        };
        let protocol = reader.as_ref().map_or(0, Reader::protocol);

        // Разборщик ставится последним: до этого момента буфер занят
        // дескрипторами, и отчёт в него ещё не запрашивался.
        device.reader = reader;
        for other in others {
            // Отказ второго интерфейса не отменяет первого.
            // SAFETY: устройство сконфигурировано, буфер ещё свободен.
            if let Err(err) = unsafe { self.bring_up_extra(device, &other) } {
                kprintln!("  usb         : slot {slot} interface {} stopped: {err}", other.interface);
            }
        }
        if device.reader.is_none() && device.extra.is_empty() {
            return Err((Stage::Enable, XhciError::UnknownHid));
        }
        Ok(protocol)
    }

    /// Поднять ещё один интерфейс HID: точка прерываний на том же слоте,
    /// протокол и разборщик — без повторного `SET_CONFIGURATION`, который
    /// сбросил бы уже настроенные точки.
    ///
    /// # Safety
    ///
    /// Устройство сконфигурировано; буфер `device.report` свободен.
    unsafe fn bring_up_extra(&mut self, device: &mut Device, found: &HidInterface) -> Result<(), XhciError> {
        let target = found.endpoint * 2 + 1;
        let interrupt = Ring::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?);
        let report = dma::alloc(PAGE_SIZE)?;
        let speed = device.speed;
        // SAFETY: контракт функции; контексты выделены.
        unsafe {
            self.clear_input(device);
            self.write_context(&device.input, 0, 1, 1 | (1 << target));
            for dword in 0..4 {
                let value = self.read_context(&device.context, 0, dword);
                self.write_context(&device.input, 1, dword, value);
            }
            let slot0 = self.read_context(&device.context, 0, 0);
            let entries = ((slot0 >> 27) & 0x1F).max(u32::from(target));
            self.write_context(&device.input, 1, 0, (slot0 & !(0x1F << 27)) | (entries << 27));
            let index = usize::from(target) + 1;
            let interval = endpoint_interval(speed, found.interval);
            let packet = u32::from(found.max_packet_size);
            self.write_context(&device.input, index, 0, u32::from(interval) << 16);
            self.write_context(&device.input, index, 1, (packet << 16) | (7 << 3) | (3 << 1));
            let dequeue = interrupt.phys() | 1;
            self.write_context(&device.input, index, 2, dequeue as u32);
            self.write_context(&device.input, index, 3, (dequeue >> 32) as u32);
            self.write_context(&device.input, index, 4, packet | (packet << 16));
        }
        // SAFETY: входной контекст заполнен.
        let configured = unsafe {
            self.command_execute(Trb {
                parameter: device.input.phys().as_u64(),
                status: 0,
                control: (ring::TRB_CONFIGURE_ENDPOINT << ring::TRB_TYPE_SHIFT) | (u32::from(device.slot) << 24),
            })
        };
        let reader = configured.and_then(|_| {
            // SAFETY: точка заведена, буфер свободен.
            unsafe { self.enable_interface(device, found) }
        });
        let mut reader = match reader {
            Ok(reader) => reader,
            Err(err) => {
                // SAFETY: точка в контексте осталась без дескрипторов в кольце.
                unsafe {
                    dma::free(interrupt.buffer());
                    dma::free(&report);
                }
                return Err(err);
            }
        };
        reader.identify(device.identity.0, device.identity.1);
        kprintln!(
            "  usb         : slot {} interface {} is a {} too, endpoint {} IN",
            device.slot,
            found.interface,
            reader.name(),
            found.endpoint
        );
        device.extra.push(ExtraHid {
            interface: found.interface,
            interrupt,
            target,
            report,
            report_len: found.max_packet_size.clamp(1, PAGE_SIZE as u16),
            reader,
            queued: false,
            described_by: found.report_len,
        });
        Ok(())
    }

    /// Bring up an Xbox pad (24.11.2026): its interrupt IN endpoint, the
    /// configuration, the interrupt OUT endpoint (an Xbox One pad is silent
    /// until it gets "power on" there), and the reader with its first packets.
    ///
    /// # Safety
    ///
    /// The device is addressed and described.
    unsafe fn bring_up_xbox(&mut self, device: &mut Device, found: &usb::gamepad::XboxInterface) -> Result<(), XhciError> {
        let (endpoint, packet, interval) = found.input;
        kprintln!(
            "  usb         : {} pad {:04x}:{:04x}, interface {}, endpoint {} IN ({}-byte), OUT {}",
            found.kind.name(),
            device.identity.0,
            device.identity.1,
            found.interface,
            endpoint,
            packet,
            found.output.map_or(alloc::string::String::from("none"), |(out, _, _)| alloc::format!("{out}"))
        );
        // SAFETY: the contract of the function.
        unsafe { self.configure_endpoint(device, endpoint, interval, packet, None) }?;
        // SAFETY: the endpoint is configured.
        unsafe {
            self.control_transfer(device, [0, usb::REQ_SET_CONFIGURATION, found.configuration, 0, 0, 0, 0, 0], 0, false)
        }?;
        if let Some((out, out_packet, out_interval)) = found.output {
            // SAFETY: configured; the report buffer is not in use yet.
            match unsafe { self.add_out_endpoint(device, out, out_packet, out_interval) } {
                Ok(pipe) => device.out = Some(pipe),
                Err(err) => kprintln!("  usb         : the pad's OUT endpoint {out} failed: {err}"),
            }
        }
        device.report_len = packet.clamp(1, PAGE_SIZE as u16);
        device.described_by = 0;
        device.interface = (found.interface, 1);
        let mut reader = Reader::Gamepad(usb::gamepad::Gamepad::xbox(found.kind, device.identity.0, device.identity.1));
        let slot = device.slot;
        while let Some(packet) = reader.take_output() {
            if let Some(pipe) = device.out.as_mut() {
                pipe.send(&self.regs, slot, &packet);
            }
        }
        device.reader = Some(reader);
        Ok(())
    }

    /// Add an interrupt OUT endpoint to a configured device (the way
    /// [`Controller::bring_up_extra`] adds an IN one).
    ///
    /// # Safety
    ///
    /// The device is configured.
    unsafe fn add_out_endpoint(&mut self, device: &mut Device, endpoint: u8, packet: u16, b_interval: u8) -> Result<OutPipe, XhciError> {
        let target = endpoint * 2;
        let ring = Ring::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?);
        let buffer = match dma::alloc(PAGE_SIZE) {
            Ok(buffer) => buffer,
            Err(err) => {
                // SAFETY: the ring was never given to the controller.
                unsafe { dma::free(ring.buffer()) };
                return Err(err.into());
            }
        };
        let speed = device.speed;
        // SAFETY: the contract of the function; the contexts exist.
        unsafe {
            self.clear_input(device);
            self.write_context(&device.input, 0, 1, 1 | (1 << target));
            for dword in 0..4 {
                let value = self.read_context(&device.context, 0, dword);
                self.write_context(&device.input, 1, dword, value);
            }
            let slot0 = self.read_context(&device.context, 0, 0);
            let entries = ((slot0 >> 27) & 0x1F).max(u32::from(target));
            self.write_context(&device.input, 1, 0, (slot0 & !(0x1F << 27)) | (entries << 27));
            let index = usize::from(target) + 1;
            let interval = endpoint_interval(speed, b_interval);
            let packet = u32::from(packet);
            self.write_context(&device.input, index, 0, u32::from(interval) << 16);
            // Type 3 - Interrupt OUT; CErr 3.
            self.write_context(&device.input, index, 1, (packet << 16) | (3 << 3) | (3 << 1));
            let dequeue = ring.phys() | 1;
            self.write_context(&device.input, index, 2, dequeue as u32);
            self.write_context(&device.input, index, 3, (dequeue >> 32) as u32);
            self.write_context(&device.input, index, 4, packet | (packet << 16));
        }
        // SAFETY: the input context is filled.
        let configured = unsafe {
            self.command_execute(Trb {
                parameter: device.input.phys().as_u64(),
                status: 0,
                control: (ring::TRB_CONFIGURE_ENDPOINT << ring::TRB_TYPE_SHIFT) | (u32::from(device.slot) << 24),
            })
        };
        if let Err(err) = configured {
            // SAFETY: the endpoint was refused; nothing points at the memory.
            unsafe {
                dma::free(ring.buffer());
                dma::free(&buffer);
            }
            return Err(err);
        }
        Ok(OutPipe { ring, target, buffer, next: 0, sent: 0 })
    }

    /// Поднять хаб: конфигурация, дескриптор хаба, точка прерываний, питание
    /// портов.
    ///
    /// # Safety
    ///
    /// Устройство адресовано и описано.
    unsafe fn bring_up_hub(&mut self, device: &mut Device, found: &HubInterface) -> Result<(), XhciError> {
        if device.speed >= regs::SPEED_SUPER {
            return Err(XhciError::SuperSpeedHub);
        }
        if device.place.depth >= HUB_DEPTH_MAX {
            return Err(XhciError::TooDeep);
        }
        // SAFETY: контракт функции.
        unsafe {
            self.control_transfer(
                device,
                [0, usb::REQ_SET_CONFIGURATION, found.configuration, 0, 0, 0, 0, 0],
                0,
                false,
            )
        }?;
        // SAFETY: хаб сконфигурирован.
        let read = unsafe {
            self.control_transfer(
                device,
                [HUB_FROM_HUB, usb::REQ_GET_DESCRIPTOR, 0, DESC_HUB, 0, 0, 9, 0],
                9,
                true,
            )
        }?;
        if read < 7 {
            return Err(XhciError::HubDescriptor);
        }
        // SAFETY: буфер выделен на страницу, прочитано `read` байт.
        let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
        let ports = bytes[2].min(15);
        // Время «обдумывания» транслятора (биты 6:5 `wHubCharacteristics`) —
        // контроллер должен знать его у высокоскоростного хаба.
        let think_time = (u32::from(u16::from_le_bytes([bytes[3], bytes[4]])) >> 5) & 0b11;
        let power_good = u64::from(bytes[5]) * 2;

        // SAFETY: см. выше.
        unsafe {
            self.configure_endpoint(
                device,
                found.endpoint,
                found.interval,
                found.max_packet_size,
                Some((ports, if device.speed == regs::SPEED_HIGH { think_time } else { 0 })),
            )
        }?;
        for port in 1..=ports {
            // SAFETY: см. выше.
            let _ = unsafe {
                self.control_transfer(
                    device,
                    [HUB_TO_PORT, HUB_REQ_SET_FEATURE, FEATURE_PORT_POWER, 0, port, 0, 0, 0],
                    0,
                    false,
                )
            };
        }
        sleep_ms(power_good.max(HUB_POWER_SETTLE_MS));

        // Карта изменений: бит на хаб и по биту на порт.
        device.report_len = found.max_packet_size.clamp(1, 4);
        device.hub = Some(Hub { ports, connected: 0, changed: 0 });
        kprintln!(
            "  usb         : {}: hub {:04x}:{:04x} in slot {}, {}, {ports} port(s)",
            device.place.name(device.port),
            device.identity.0,
            device.identity.1,
            device.slot,
            regs::speed_name(device.speed)
        );
        Ok(())
    }

    /// Поднять накопитель: конфигурация и две bulk-точки. Команды SCSI — позже,
    /// в [`super::storage`].
    ///
    /// # Safety
    ///
    /// Устройство адресовано и описано.
    unsafe fn bring_up_storage(&mut self, device: &mut Device, found: &StorageInterface) -> Result<(), XhciError> {
        // SAFETY: контракт функции.
        unsafe {
            self.control_transfer(
                device,
                [0, usb::REQ_SET_CONFIGURATION, found.configuration, 0, 0, 0, 0, 0],
                0,
                false,
            )
        }?;
        let in_target = (found.bulk_in & 0x0F) * 2 + 1;
        let out_target = (found.bulk_out & 0x0F) * 2;
        let big = if cfg!(target_arch = "x86_64")
            && device.speed >= regs::SPEED_SUPER
            && STORAGE_BIG.load(Ordering::Relaxed)
        {
            let frames = STORAGE_BUFFER_SUPER / PAGE_SIZE;
            crate::mm::frame::with(|f| f.allocate_aligned(frames, 0x1_0000 / PAGE_SIZE)).flatten().map(|base| (base, frames))
        } else {
            None
        };
        let data = if big.is_some() {
            dma::alloc(0)?
        } else {
            match dma::alloc(STORAGE_BUFFER) {
                Ok(data) => data,
                Err(_) => dma::alloc(STORAGE_BUFFER_SMALL)?,
            }
        };
        // The whole buffer is the window (hw-log15): a transfer crossing a
        // 64 KiB boundary is a chain of TRBs (`storage_bulk`).
        let window = (0, big.map_or(data.len(), |(_, frames)| frames * PAGE_SIZE));
        // Состояние ставится до команды: при её отказе буферы вернёт
        // `free_device`.
        device.storage = Some(Storage {
            found: *found,
            bulk_in: Ring::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?),
            bulk_out: Ring::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?),
            in_target,
            out_target,
            data,
            big,
            window,
            awaited: 0,
            done: None,
            td: [(0, 0); STORAGE_TD_MAX],
            td_count: 0,
            td_closed: true,
            sick_until: 0,
        });
        let Some(storage) = device.storage.as_ref() else {
            return Err(XhciError::NoDevice);
        };
        let rings = (storage.bulk_in.phys(), storage.bulk_out.phys());
        // SAFETY: контракт функции; кольца выделены.
        unsafe {
            self.configure_bulk(device, (in_target, found.in_packet, rings.0), (out_target, found.out_packet, rings.1))
        }?;
        kprintln!(
            "  usb         : slot {} is a mass storage device, interface {}, bulk IN {:#04x} OUT {:#04x}, {} KiB window",
            device.slot,
            found.interface,
            found.bulk_in,
            found.bulk_out,
            window.1 / 1024
        );
        Ok(())
    }

    /// Завести пару bulk-точек одной командой `Configure Endpoint`: для каждой —
    /// цель (идентификатор контекста), размер пакета и адрес кольца.
    ///
    /// # Safety
    ///
    /// Устройство адресовано и сконфигурировано, кольца выделены.
    unsafe fn configure_bulk(
        &mut self,
        device: &Device,
        bulk_in: (u8, u16, u64),
        bulk_out: (u8, u16, u64),
    ) -> Result<(), XhciError> {
        let (in_target, out_target) = (bulk_in.0, bulk_out.0);
        // SAFETY: контракт функции; контексты выделены.
        unsafe {
            self.clear_input(device);
            self.write_context(&device.input, 0, 1, 1 | (1 << in_target) | (1 << out_target));
            for dword in 0..4 {
                let value = self.read_context(&device.context, 0, dword);
                self.write_context(&device.input, 1, dword, value);
            }
            let slot0 = self.read_context(&device.context, 0, 0);
            let entries = u32::from(in_target.max(out_target));
            self.write_context(&device.input, 1, 0, (slot0 & !(0x1F << 27)) | (entries << 27));
            // Тип точки: 2 — Bulk OUT, 6 — Bulk IN; `CErr = 3`; средняя длина
            // передачи для bulk — 3 КиБ, как советует спецификация.
            for (target, kind, packet, ring) in [
                (in_target, 6u32, bulk_in.1, bulk_in.2),
                (out_target, 2u32, bulk_out.1, bulk_out.2),
            ] {
                let index = usize::from(target) + 1;
                let dequeue = ring | 1;
                self.write_context(&device.input, index, 0, 0);
                self.write_context(&device.input, index, 1, (u32::from(packet) << 16) | (kind << 3) | (3 << 1));
                self.write_context(&device.input, index, 2, dequeue as u32);
                self.write_context(&device.input, index, 3, (dequeue >> 32) as u32);
                self.write_context(&device.input, index, 4, 3072);
            }
        }
        // SAFETY: входной контекст заполнен.
        unsafe {
            self.command_execute(Trb {
                parameter: device.input.phys().as_u64(),
                status: 0,
                control: (ring::TRB_CONFIGURE_ENDPOINT << ring::TRB_TYPE_SHIFT)
                    | (u32::from(device.slot) << 24),
            })
        }?;
        Ok(())
    }

    /// Поднять сетевую функцию: конфигурация, bulk-точки, альтернатива
    /// интерфейса данных. Рукопожатие RNDIS и адрес — позже, в
    /// [`super::net`].
    ///
    /// # Safety
    ///
    /// Устройство адресовано и описано.
    unsafe fn bring_up_net(&mut self, device: &mut Device, found: &NetInterface) -> Result<(), XhciError> {
        // SAFETY: контракт функции.
        unsafe {
            self.control_transfer(
                device,
                [0, usb::REQ_SET_CONFIGURATION, found.configuration, 0, 0, 0, 0, 0],
                0,
                false,
            )
        }?;
        let in_target = (found.bulk_in & 0x0F) * 2 + 1;
        let out_target = (found.bulk_out & 0x0F) * 2;
        device.net = Some(Net {
            found: *found,
            bulk_in: Ring::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?),
            bulk_out: Ring::new(dma::alloc(RING_ENTRIES * ring::TRB_LEN)?),
            in_target,
            out_target,
            rx: dma::alloc(NET_SLOT * NET_RX_SLOTS)?,
            rx_trb: [0; NET_RX_SLOTS],
            rx_done: alloc::collections::VecDeque::new(),
            tx: dma::alloc(NET_SLOT * NET_TX_SLOTS)?,
            tx_trb: [0; NET_TX_SLOTS],
        });
        let Some(net) = device.net.as_ref() else {
            return Err(XhciError::NoDevice);
        };
        let rings = (net.bulk_in.phys(), net.bulk_out.phys());
        // SAFETY: контракт функции; кольца выделены.
        unsafe {
            self.configure_bulk(device, (in_target, found.in_packet, rings.0), (out_target, found.out_packet, rings.1))
        }?;
        if found.data_alt != 0 {
            // SET_INTERFACE: у ECM точки данных есть только в альтернативе 1,
            // нулевая — «интерфейс выключен».
            // SAFETY: см. выше.
            unsafe {
                self.control_transfer(device, [0x01, 11, found.data_alt, 0, found.data, 0, 0, 0], 0, false)
            }?;
        }
        kprintln!(
            "  usb         : slot {} is a USB network adapter ({}), bulk IN {:#04x} OUT {:#04x}",
            device.slot,
            match found.protocol {
                NetProtocol::Rndis => "RNDIS",
                NetProtocol::Ecm => "CDC ECM",
            },
            found.bulk_in,
            found.bulk_out
        );
        Ok(())
    }

    /// Поставить свободные приёмные ячейки сетевой функции в кольцо.
    ///
    /// # Safety
    ///
    /// Устройство с индексом `index` — сетевая функция в списке.
    unsafe fn queue_rx(&mut self, index: usize) {
        let device = &mut self.devices[index];
        let slot = device.slot;
        let Some(net) = device.net.as_mut() else {
            return;
        };
        let mut rang = false;
        for cell in 0..NET_RX_SLOTS {
            if net.rx_trb[cell] != 0 || net.rx_done.iter().any(|(done, _)| *done == cell) {
                continue;
            }
            net.rx_trb[cell] = net.bulk_in.push(Trb {
                parameter: net.rx.phys().as_u64() + (cell * NET_SLOT) as u64,
                status: NET_SLOT as u32,
                control: (ring::TRB_NORMAL << ring::TRB_TYPE_SHIFT) | ring::TRB_IOC | (1 << 2),
            });
            rang = true;
        }
        let target = net.in_target;
        if rang {
            // SAFETY: дескрипторы записаны целиком до звонка.
            unsafe { self.regs.ring_doorbell(slot, target) };
        }
    }

    /// Сбросить остановленную bulk-точку накопителя: `Reset Endpoint`,
    /// `Set TR Dequeue Pointer` и `CLEAR_FEATURE(ENDPOINT_HALT)` устройству.
    ///
    /// # Safety
    ///
    /// Устройство с индексом `index` — накопитель в списке.
    unsafe fn recover_endpoint(&mut self, index: usize, dir_in: bool) {
        // SAFETY: контракт функции.
        unsafe { self.recover_endpoint_with(index, dir_in, true) };
    }

    /// [`Controller::recover_endpoint`] по состоянию точки (hw-log18): `Reset
    /// Endpoint` — только остановленной ошибкой (Halted), `Set TR Dequeue` —
    /// Halted или Stopped; работающую точку не трогать (иначе «context state
    /// error» на каждую попытку). `clear_device` — слать устройству
    /// `CLEAR_FEATURE(ENDPOINT_HALT)` (не слать, если оно не отвечает на
    /// управляющие запросы: каждый — 500 мс под замком контроллеров).
    ///
    /// # Safety
    ///
    /// Устройство с индексом `index` — накопитель в списке.
    unsafe fn recover_endpoint_with(&mut self, index: usize, dir_in: bool, clear_device: bool) {
        let device = &self.devices[index];
        let slot = device.slot;
        let Some(storage) = device.storage.as_ref() else {
            return;
        };
        let (target, address, dequeue) = if dir_in {
            (storage.in_target, storage.found.bulk_in, storage.bulk_in.enqueue_pointer())
        } else {
            (storage.out_target, storage.found.bulk_out, storage.bulk_out.enqueue_pointer())
        };
        // EP State, xHCI 6.2.3: 0 disabled, 1 running, 2 halted, 3 stopped, 4 error.
        // SAFETY: выходной контекст устройства выделен под 32 контекста.
        let state = unsafe { self.read_context(&device.context, usize::from(target), 0) } & 7;
        let on = (u32::from(target) << 16) | (u32::from(slot) << 24);
        // SAFETY: контракт функции.
        unsafe {
            if state == 2 {
                if let Err(err) = self.command_execute(Trb {
                    parameter: 0,
                    status: 0,
                    control: (ring::TRB_RESET_ENDPOINT << ring::TRB_TYPE_SHIFT) | on,
                }) {
                    kprintln!("  usb-storage : resetting endpoint {address:#04x} failed: {err}");
                }
            }
            if state == 2 || state == 3 {
                let _ = self.command_execute(Trb {
                    parameter: dequeue,
                    status: 0,
                    control: (ring::TRB_SET_TR_DEQUEUE << ring::TRB_TYPE_SHIFT) | on,
                });
            }
            // CLEAR_FEATURE(ENDPOINT_HALT) точке: получатель — точка (2).
            if clear_device {
                let _ = self.slot_control(slot, [0x02, 1, 0, 0, address, 0, 0, 0], 0, false);
            }
        }
    }

    /// Пройти все порты хаба. Возвращает новые клавиатуру и указатель и
    /// признак «что-то изменилось».
    ///
    /// # Safety
    ///
    /// Хаб в слоте `hub` поднят и стоит в списке устройств; вызов из задачи.
    unsafe fn scan_hub(&mut self, hub: u8) -> (bool, bool, bool) {
        let Some(ports) = self.find(hub).and_then(|d| d.hub).map(|h| h.ports) else {
            return (false, false, false);
        };
        let (mut keyboard, mut mouse, mut changed) = (false, false, false);
        for port in 1..=ports {
            // SAFETY: контракт функции.
            let (k, m, c) = unsafe { self.check_hub_port(hub, port) };
            keyboard |= k;
            mouse |= m;
            changed |= c;
        }
        (keyboard, mouse, changed)
    }

    /// Хабы, приславшие карту изменений, — по одному, все их порты.
    ///
    /// # Safety
    ///
    /// Вызов из задачи, контроллер работает.
    unsafe fn scan_changed_hubs(&mut self) -> (bool, bool, bool) {
        let hubs: Vec<(u8, u32)> = self
            .devices
            .iter()
            .filter_map(|d| d.hub.filter(|h| h.changed != 0).map(|h| (d.slot, h.changed)))
            .collect();
        let (mut keyboard, mut mouse, mut changed) = (false, false, false);
        for (hub, bits) in hubs {
            if let Some(state) = self.find_mut(hub).and_then(|d| d.hub.as_mut()) {
                state.changed = 0;
            }
            if bits & 1 != 0 {
                // Изменение у самого хаба (питание, перегрузка): признаки
                // снимаются, иначе хаб будет присылать карту без конца.
                // SAFETY: контракт функции.
                unsafe { self.clear_hub_changes(hub) };
            }
            // SAFETY: контракт функции; хаб из списка устройств.
            let (k, m, c) = unsafe { self.scan_hub(hub) };
            keyboard |= k;
            mouse |= m;
            changed |= c;
        }
        (keyboard, mouse, changed)
    }

    /// Снять признаки изменений самого хаба: `C_HUB_LOCAL_POWER` и
    /// `C_HUB_OVER_CURRENT`.
    ///
    /// # Safety
    ///
    /// См. [`Controller::scan_changed_hubs`].
    unsafe fn clear_hub_changes(&mut self, hub: u8) {
        // SAFETY: контракт функции.
        let Ok(read) = (unsafe {
            self.slot_control(hub, [HUB_FROM_HUB, HUB_REQ_GET_STATUS, 0, 0, 0, 0, 4, 0], 4, true)
        }) else {
            return;
        };
        let change = self.hub_word(hub, read, 2);
        for feature in 0..2u8 {
            if change & (1 << feature) != 0 {
                // SAFETY: см. выше.
                let _ = unsafe {
                    self.slot_control(hub, [HUB_TO_HUB, HUB_REQ_CLEAR_FEATURE, feature, 0, 0, 0, 0, 0], 0, false)
                };
            }
        }
    }

    /// Сверить один порт хаба с тем, что о нём известно, и поднять или забыть
    /// устройство. Возвращает новые клавиатуру и указатель и признак «что-то
    /// изменилось».
    ///
    /// # Safety
    ///
    /// См. [`Controller::scan_hub`].
    unsafe fn check_hub_port(&mut self, hub: u8, port: u8) -> (bool, bool, bool) {
        let nothing = (false, false, false);
        let Some(known) = self.find(hub).and_then(|d| d.hub).map(|h| h.connected & (1 << port) != 0)
        else {
            return nothing;
        };
        // SAFETY: контракт функции.
        let (status, change) = match unsafe { self.hub_port_status(hub, port) } {
            Ok(state) => state,
            Err(err) => {
                kprintln!("  usb         : hub {hub} port {port}: the port status could not be read: {err}");
                return nothing;
            }
        };
        // Все признаки изменений снимаются: оставленный признак хаб
        // повторял бы в карте изменений без конца.
        for bit in 0..5u8 {
            if change & (1 << bit) != 0 {
                // SAFETY: см. выше.
                let _ = unsafe { self.hub_port_feature(hub, port, false, FEATURE_C_PORT_FIRST + bit) };
            }
        }
        let connected = status & HUB_PORT_CONNECTION != 0;
        // Переподключение между двумя сверками: признак изменения стоит, а
        // устройство, которое мы знали, на порту уже другое.
        let replugged = known && connected && change & HUB_CHANGE_CONNECTION != 0;

        if known && (!connected || replugged) {
            // SAFETY: устройства на порту больше нет.
            unsafe { self.forget_subtree(hub, port) };
            self.set_hub_bit(hub, port, false);
            if !replugged {
                return (false, false, true);
            }
        }
        if !connected || (known && !replugged) {
            return nothing;
        }

        // Бит ставится до попытки: отказавшее устройство не должно
        // сбрасываться заново на каждой сверке.
        self.set_hub_bit(hub, port, true);
        kprintln!("  usb         : hub {hub} port {port}: connected, resetting");
        sleep_ms(PORT_DEBOUNCE_MS);
        // SAFETY: см. выше.
        let speed = match unsafe { self.reset_hub_port(hub, port) } {
            Ok(speed) => speed,
            Err(err) => {
                kprintln!("  usb         : hub {hub} port {port} failed while {}: {err}", Stage::Reset);
                super::events::record(
                    super::events::Change::Failed,
                    "xhci",
                    failure_kind(&err),
                    (0, 0),
                    alloc::format!("hub {hub} port {port}"),
                    alloc::format!("{}: {err}", Stage::Reset),
                );
                let root = self.find(hub).map_or(0, |d| d.port);
                self.last_error = Some((root, Stage::Reset, err));
                return (false, false, true);
            }
        };
        let Some((root, place)) = self.find(hub).map(|d| (d.port, Place::child(d, port, speed))) else {
            return nothing;
        };
        kprintln!(
            "  usb         : device on hub {hub} port {port}, {}{}",
            regs::speed_name(speed),
            if place.tt.0 != 0 { ", through the hub's translator" } else { "" }
        );
        self.failed_identity = (0, 0);
        self.failed_slot = 0;
        // SAFETY: порт хаба сброшен и разрешён.
        let mut outcome = unsafe { self.attach_device(root, place, speed, false) };
        // Повторы, как у корневого порта (14.12): новый сброс порта хаба и
        // адрес в два шага.
        let mut attempt = 1u8;
        while let Err((stage, err)) = outcome {
            let line = alloc::format!(
                "hub {hub} port {port} attempt {attempt}/{ATTACH_TRIES} failed while {stage}: {err}; {:04x}:{:04x}, speed {}, slot {}",
                self.failed_identity.0,
                self.failed_identity.1,
                regs::speed_name(speed),
                self.failed_slot,
            );
            kprintln!("  usb         : {line}");
            super::events::note_failure(line);
            if attempt >= ATTACH_TRIES || !retriable(&err) {
                break;
            }
            attempt += 1;
            sleep_ms(ATTACH_RETRY_MS);
            // SAFETY: см. выше.
            let speed = match unsafe { self.reset_hub_port(hub, port) } {
                Ok(speed) => speed,
                Err(err) => {
                    outcome = Err((Stage::Reset, err));
                    break;
                }
            };
            let Some(place) = self.find(hub).map(|d| Place::child(d, port, speed)) else {
                break;
            };
            self.failed_slot = 0;
            // SAFETY: порт хаба сброшен заново.
            outcome = unsafe { self.attach_device(root, place, speed, true) };
        }
        match outcome {
            Ok((keyboard, mouse)) => (keyboard, mouse, true),
            Err((stage, err)) => {
                kprintln!("  usb         : hub {hub} port {port} failed while {stage}: {err}");
                super::events::record(
                    super::events::Change::Failed,
                    "xhci",
                    failure_kind(&err),
                    core::mem::take(&mut self.failed_identity),
                    alloc::format!("hub {hub} port {port}"),
                    alloc::format!("{stage}: {err}"),
                );
                self.last_error = Some((root, stage, err));
                (false, false, true)
            }
        }
    }

    fn set_hub_bit(&mut self, hub: u8, port: u8, on: bool) {
        if let Some(state) = self.find_mut(hub).and_then(|d| d.hub.as_mut()) {
            if on {
                state.connected |= 1 << port;
            } else {
                state.connected &= !(1 << port);
            }
        }
    }

    fn find(&self, slot: u8) -> Option<&Device> {
        self.devices.iter().find(|d| d.slot == slot)
    }

    fn find_mut(&mut self, slot: u8) -> Option<&mut Device> {
        self.devices.iter_mut().find(|d| d.slot == slot)
    }

    /// Слово из ответа хаба, лежащего в его буфере (`read` байт).
    fn hub_word(&self, hub: u8, read: usize, at: usize) -> u16 {
        match self.find(hub) {
            Some(device) if read >= at + 2 => {
                // SAFETY: буфер выделен на страницу; читается внутри ответа.
                let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
                u16::from_le_bytes([bytes[at], bytes[at + 1]])
            }
            _ => 0,
        }
    }

    /// Состояние порта хаба: `(status, change)`.
    ///
    /// # Safety
    ///
    /// Хаб сконфигурирован и стоит в списке устройств.
    unsafe fn hub_port_status(&mut self, hub: u8, port: u8) -> Result<(u16, u16), XhciError> {
        // SAFETY: контракт функции.
        let read = unsafe {
            self.slot_control(hub, [HUB_FROM_PORT, HUB_REQ_GET_STATUS, 0, 0, port, 0, 4, 0], 4, true)
        }?;
        if read < 4 {
            return Err(XhciError::ShortDescriptor);
        }
        Ok((self.hub_word(hub, read, 0), self.hub_word(hub, read, 2)))
    }

    /// `SET_FEATURE` или `CLEAR_FEATURE` у порта хаба.
    ///
    /// # Safety
    ///
    /// См. [`Controller::hub_port_status`].
    unsafe fn hub_port_feature(&mut self, hub: u8, port: u8, set: bool, feature: u8) -> Result<(), XhciError> {
        let request = if set { HUB_REQ_SET_FEATURE } else { HUB_REQ_CLEAR_FEATURE };
        // SAFETY: контракт функции.
        unsafe { self.slot_control(hub, [HUB_TO_PORT, request, feature, 0, port, 0, 0, 0], 0, false) }
            .map(|_| ())
    }

    /// Сбросить порт хаба и узнать скорость устройства на нём (номер скорости
    /// xHCI).
    ///
    /// # Safety
    ///
    /// См. [`Controller::hub_port_status`].
    unsafe fn reset_hub_port(&mut self, hub: u8, port: u8) -> Result<u32, XhciError> {
        // SAFETY: контракт функции.
        unsafe { self.hub_port_feature(hub, port, true, FEATURE_PORT_RESET) }?;
        let mut timeout = Timeout::new(PORT_RESET_TIMEOUT_MS);
        loop {
            sleep_ms(10);
            // SAFETY: см. выше.
            let (status, change) = unsafe { self.hub_port_status(hub, port) }?;
            if change & HUB_CHANGE_RESET != 0
                || (status & HUB_PORT_RESET == 0 && status & HUB_PORT_ENABLE != 0)
            {
                break;
            }
            if timeout.expired() {
                return Err(XhciError::PortResetTimeout(port));
            }
        }
        // SAFETY: см. выше.
        let _ = unsafe { self.hub_port_feature(hub, port, false, FEATURE_C_PORT_FIRST + 4) };
        sleep_ms(PORT_RECOVERY_MS);
        // SAFETY: см. выше.
        let (status, _) = unsafe { self.hub_port_status(hub, port) }?;
        if status & HUB_PORT_ENABLE == 0 {
            return Err(XhciError::PortResetTimeout(port));
        }
        Ok(if status & HUB_PORT_LOW_SPEED != 0 {
            regs::SPEED_LOW
        } else if status & HUB_PORT_HIGH_SPEED != 0 {
            regs::SPEED_HIGH
        } else {
            regs::SPEED_FULL
        })
    }

    /// Записать слово в контекст.
    ///
    /// `index` — номер контекста внутри структуры (0 — управляющий у входного,
    /// слот у выходного), `dword` — номер слова внутри контекста.
    ///
    /// # Safety
    ///
    /// Буфер должен быть выделен под нужное число контекстов.
    unsafe fn write_context(&self, buffer: &DmaBuffer, index: usize, dword: usize, value: u32) {
        let offset = index * self.regs.context_size + dword * 4;
        debug_assert!(offset + 4 <= buffer.len());
        // SAFETY: контракт функции; смещение внутри буфера.
        unsafe { buffer.as_ptr::<u8>().add(offset).cast::<u32>().write_volatile(value) };
    }

    /// # Safety
    ///
    /// См. [`Controller::write_context`].
    unsafe fn read_context(&self, buffer: &DmaBuffer, index: usize, dword: usize) -> u32 {
        let offset = index * self.regs.context_size + dword * 4;
        debug_assert!(offset + 4 <= buffer.len());
        // SAFETY: контракт функции.
        unsafe { buffer.as_ptr::<u8>().add(offset).cast::<u32>().read_volatile() }
    }

    /// Обнулить входной контекст.
    ///
    /// Обязательно перед каждой командой, которая его читает: контроллер разбирает
    /// структуру целиком, и оставшиеся от прошлой команды поля он истолкует как
    /// требование их применить.
    ///
    /// # Safety
    ///
    /// См. [`Controller::write_context`].
    unsafe fn clear_input(&self, device: &Device) {
        let words = device.input.len() / 4;
        for index in 0..words {
            // SAFETY: индекс внутри буфера.
            unsafe { device.input.as_ptr::<u32>().add(index).write_volatile(0) };
        }
    }

    /// Выдать устройству адрес: команда `Address Device`.
    ///
    /// # Safety
    ///
    /// Слот должен быть выделен, а контексты — принадлежать этому слоту.
    ///
    /// `bsr` (14.12) — Block Set Address Request: контроллер готовит слот,
    /// но `SET_ADDRESS` устройству не шлёт (оно остаётся на адресе 0);
    /// `max_packet` — размер пакета управляющей точки для контекста.
    unsafe fn address_device(&mut self, device: &mut Device, speed: u32, bsr: bool, max_packet: u16) -> Result<(), XhciError> {
        // SAFETY: контракт функции.
        unsafe { self.clear_input(device) };

        // Управляющий контекст: добавляем слот (бит 0) и точку 0 (бит 1).
        // SAFETY: см. выше.
        unsafe { self.write_context(&device.input, 0, 1, 0b11) };

        // Контекст слота. `Context Entries` = 1 означает «описана одна точка,
        // нулевая»; поле считает контексты, а не точки, поэтому единица здесь —
        // это EP0 и ничего больше.
        //
        // За хабом (фаза 68l) — ещё путь от корневого порта (route string) и,
        // у медленного устройства за быстрым хабом, транслятор: слот хаба и
        // номер его порта.
        let place = device.place;
        // SAFETY: см. выше.
        unsafe {
            self.write_context(&device.input, 1, 0, (1 << 27) | (speed << 20) | place.route);
            self.write_context(&device.input, 1, 1, u32::from(device.port) << 16);
            self.write_context(
                &device.input,
                1,
                2,
                u32::from(place.tt.0) | (u32::from(place.tt.1) << 8),
            );
        }

        // Контекст управляющей точки. `CErr = 3` — сколько раз контроллер
        // повторит передачу при ошибке шины; ноль означал бы «не повторять», и
        // единственная помеха на линии выглядела бы как отказ устройства.
        // Указатель — туда, где кольцо сейчас (14.12): после шага с BSR=1
        // по нему уже прошла передача, а второй `Address Device` заново
        // берёт точку из входного контекста.
        let dequeue = device.ep0.enqueue_pointer();
        // SAFETY: см. выше.
        unsafe {
            self.write_context(&device.input, 2, 1, (u32::from(max_packet) << 16) | (4 << 3) | (3 << 1));
            self.write_context(&device.input, 2, 2, dequeue as u32);
            self.write_context(&device.input, 2, 3, (dequeue >> 32) as u32);
            // Средняя длина передачи: подсказка контроллеру для планирования
            // полосы. Для управляющей точки спецификация предписывает 8.
            self.write_context(&device.input, 2, 4, 8);
        }

        // SAFETY: контракт функции; входной контекст заполнен.
        unsafe {
            self.command_execute(Trb {
                parameter: device.input.phys().as_u64(),
                status: 0,
                control: (ring::TRB_ADDRESS_DEVICE << ring::TRB_TYPE_SHIFT)
                    | (u32::from(device.slot) << 24)
                    | if bsr { TRB_BSR } else { 0 },
            })
        }?;
        device.max_packet0 = max_packet;
        Ok(())
    }

    /// Адрес в два шага (14.12), как Linux поднимает устройство на xHCI
    /// «новой схемой» (`hub_port_init`, `use_new_scheme`):
    ///
    /// 1. `Address Device` с BSR=1 — слот в состоянии Default, устройство на
    ///    адресе 0, `SET_ADDRESS` не уходит;
    /// 2. `GET_DESCRIPTOR(DEVICE)` на 64 байта (low speed — 8): из первых
    ///    восьми — настоящий размер пакета управляющей точки;
    /// 3. `Evaluate Context` с ним;
    /// 4. `Address Device` с BSR=0 — теперь `SET_ADDRESS`.
    ///
    /// Устройство, у которого `SET_ADDRESS` первым запросом после сброса не
    /// проходит (ошибка транзакции), так обычно поднимается.
    ///
    /// # Safety
    ///
    /// См. [`Controller::address_device`].
    unsafe fn address_two_step(&mut self, device: &mut Device) -> Result<(), XhciError> {
        let speed = device.speed;
        // Full speed — 64, как у Linux: устройство с пакетом 8 ответит
        // коротким пакетом, и первых восьми байт хватит.
        let guess = if speed == regs::SPEED_FULL { 64 } else { regs::default_max_packet_size(speed) };
        // SAFETY: контракт функции.
        unsafe { self.address_device(device, speed, true, guess) }?;
        let want = if speed == regs::SPEED_LOW { 8 } else { 64 };
        // SAFETY: слот в Default, точка 0 сообщена контроллеру.
        let read = unsafe { self.get_descriptor(device, usb::DESC_DEVICE, 0, want) }?;
        if read < 8 {
            return Err(XhciError::ShortDescriptor);
        }
        // SAFETY: буфер выделен на страницу, прочитано не больше `want`.
        let raw = unsafe { device.report.as_ptr::<u8>().add(7).read_volatile() };
        let packet = if speed >= regs::SPEED_SUPER {
            1u16 << raw.min(15)
        } else if matches!(raw, 8 | 16 | 32 | 64) {
            u16::from(raw)
        } else {
            regs::default_max_packet_size(speed)
        };
        kprintln!(
            "  usb         : slot {}: BSR=1 step read {read} byte(s) at address 0, {packet}-byte control packets",
            device.slot
        );
        if packet != guess {
            // SAFETY: слот в Default — Evaluate Context разрешён.
            unsafe { self.update_max_packet(device, packet) }?;
        }
        // SAFETY: см. выше.
        unsafe { self.address_device(device, speed, false, packet) }
    }

    /// Прочитать дескрипторы и понять, хаб это или HID.
    ///
    /// # Safety
    ///
    /// Устройство должно быть адресовано.
    unsafe fn describe_device(
        &mut self,
        device: &mut Device,
        speed: u32,
    ) -> Result<Described, XhciError> {
        // Первые восемь байт дескриптора устройства: больше читать нельзя, пока
        // неизвестен размер пакета управляющей точки, — а он лежит именно в этих
        // восьми байтах (байт 7). Классическая курица с яйцом, решённая
        // спецификацией: чтение восьми байт обязано работать при любом размере
        // пакета.
        // SAFETY: контракт функции.
        let read = unsafe { self.get_descriptor(device, usb::DESC_DEVICE, 0, 8) }?;
        if read < 8 {
            return Err(XhciError::ShortDescriptor);
        }
        // SAFETY: буфер отчётов используется и как приёмник дескрипторов; он
        // выделен на страницу, читается ровно столько, сколько передано.
        let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
        let desc = usb::DeviceDescriptor::parse(bytes).ok_or(XhciError::ShortDescriptor)?;
        // У USB 3 поле — показатель степени: 9 означает 512 байт (фаза 68n,
        // накопитель VirtualBox). Записать в контекст девятку значило бы
        // попросить у контроллера пакеты по 9 байт.
        let max_packet = if speed >= regs::SPEED_SUPER {
            1u16 << desc.max_packet_size0.min(15)
        } else {
            u16::from(desc.max_packet_size0)
        };
        kprintln!(
            "  usb         : USB {}.{:02x} device, {}-byte control packets",
            desc.usb_version >> 8,
            desc.usb_version & 0xFF,
            max_packet
        );

        // Размер пакета оказался не тем, что предполагалось по скорости, —
        // контроллеру надо сообщить настоящий, иначе следующая же передача
        // длиннее пакета разъедется по границам. Сравнивается именно с тем
        // значением, которое было записано в контекст (см. `address_device`), а
        // не с чем-то отдельно взятым: расхождение возможно только у low- и
        // full-speed, где предполагалось 8, а разрешены и 16, 32, 64.
        if max_packet != device.max_packet0 {
            // SAFETY: см. выше.
            unsafe { self.update_max_packet(device, max_packet) }?;
        }

        // Полный дескриптор устройства — ради одних только идентификаторов.
        // Читается отдельной передачей, потому что первые восемь байт их не
        // содержат, а знать, кто перед нами, надо на любой машине: на той, где
        // журнала нет, это единственный способ отличить два разных устройства
        // от одного, увиденного дважды. Отказ здесь не смертелен — устройство
        // останется безымянным, и только.
        // Класс устройства (байт 4) — оттуда же: хаб объявляет себя им. Число
        // конфигураций (байт 17) — для сетевой функции не в первой.
        let mut class = 0;
        let mut configurations = 1u8;
        // SAFETY: см. выше.
        if let Ok(read) = unsafe { self.get_descriptor(device, usb::DESC_DEVICE, 0, 18) } {
            // SAFETY: см. выше.
            let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
            if let Some(full) = usb::DeviceDescriptor::parse(bytes) {
                device.identity = (full.vendor, full.product);
            }
            if read >= 5 {
                class = bytes[4];
            }
            if read >= 18 {
                configurations = bytes[17];
            }
        }

        // Дескриптор конфигурации: сначала девять байт, чтобы узнать полную
        // длину, потом всё целиком. Читать сразу «побольше» нельзя — устройство
        // вправе ответить ошибкой на запрос длиннее того, что у него есть.
        // SAFETY: см. выше.
        let read = unsafe { self.get_descriptor(device, usb::DESC_CONFIGURATION, 0, 9) }?;
        if read < 9 {
            return Err(XhciError::ShortDescriptor);
        }
        // SAFETY: см. выше.
        let total = {
            let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
            u16::from_le_bytes([bytes[2], bytes[3]])
        };
        let total = total.min(PAGE_SIZE as u16);
        let total0 = total;

        // SAFETY: см. выше.
        let read = unsafe { self.get_descriptor(device, usb::DESC_CONFIGURATION, 0, total) }?;
        // SAFETY: см. выше.
        let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
        let interface_class =
            if bytes.len() >= 18 && bytes[10] == usb::DESC_INTERFACE { bytes[14] } else { 0 };
        if class == CLASS_HUB || interface_class == CLASS_HUB {
            return find_hub_endpoint(bytes).map(Described::Hub).ok_or(XhciError::HubDescriptor);
        }
        if let Some(found) = find_storage(bytes) {
            return Ok(Described::Storage(found));
        }
        if let Some(found) = find_net(bytes) {
            return Ok(Described::Net(found));
        }
        // Xbox pads (24.11.2026): a vendor interface, not HID.
        if let Some(found) = usb::gamepad::find_xbox(bytes) {
            return Ok(Described::Xbox(found));
        }
        if usb::find_hid(bytes).is_none() && configurations > 1 {
            // Сетевая функция бывает не в первой конфигурации: у адаптеров на
            // RTL8153 первая — своя, а CDC ECM — во второй.
            for index in 1..configurations.min(4) {
                // SAFETY: см. выше.
                let Ok(read) = (unsafe { self.get_descriptor(device, usb::DESC_CONFIGURATION, index, 9) }) else {
                    continue;
                };
                if read < 9 {
                    continue;
                }
                // SAFETY: см. выше.
                let total = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
                let total = u16::from_le_bytes([total[2], total[3]]).min(PAGE_SIZE as u16);
                // SAFETY: см. выше.
                let Ok(read) = (unsafe { self.get_descriptor(device, usb::DESC_CONFIGURATION, index, total) }) else {
                    continue;
                };
                // SAFETY: см. выше.
                let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
                if let Some(found) = find_net(bytes) {
                    return Ok(Described::Net(found));
                }
            }
            // SAFETY: см. выше; первая конфигурация — обратно в буфер.
            let read = unsafe { self.get_descriptor(device, usb::DESC_CONFIGURATION, 0, total0) }?;
            // SAFETY: см. выше.
            let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
            return hid_interfaces(bytes);
        }
        hid_interfaces(bytes)
    }

    /// Сообщить контроллеру настоящий размер пакета управляющей точки.
    ///
    /// # Safety
    ///
    /// Устройство должно быть адресовано.
    unsafe fn update_max_packet(&mut self, device: &mut Device, size: u16) -> Result<(), XhciError> {
        // SAFETY: контракт функции.
        unsafe {
            self.clear_input(device);
            // Только точка 0 — слот не меняется.
            self.write_context(&device.input, 0, 1, 0b10);
            let dequeue = device.ep0.phys() | 1;
            self.write_context(&device.input, 2, 1, (u32::from(size) << 16) | (4 << 3) | (3 << 1));
            self.write_context(&device.input, 2, 2, dequeue as u32);
            self.write_context(&device.input, 2, 3, (dequeue >> 32) as u32);
            self.write_context(&device.input, 2, 4, 8);
        }
        // SAFETY: входной контекст заполнен.
        unsafe {
            self.command_execute(Trb {
                parameter: device.input.phys().as_u64(),
                status: 0,
                control: (ring::TRB_EVALUATE_CONTEXT << ring::TRB_TYPE_SHIFT)
                    | (u32::from(device.slot) << 24),
            })
        }?;
        device.max_packet0 = size;
        Ok(())
    }

    /// Добавить точку прерываний: команда `Configure Endpoint`.
    ///
    /// `hub` — число портов и время транслятора, если устройство — хаб:
    /// контроллер должен знать это о хабе до первого устройства за ним.
    ///
    /// # Safety
    ///
    /// Устройство должно быть адресовано, а кольцо точки — существовать.
    unsafe fn configure_endpoint(
        &mut self,
        device: &mut Device,
        endpoint: u8,
        b_interval: u8,
        max_packet_size: u16,
        hub: Option<(u8, u32)>,
    ) -> Result<(), XhciError> {
        let speed = device.speed;
        // Идентификатор контекста точки: `2 * номер + 1` для направления IN. Он
        // же — цель дверного звонка.
        let target = endpoint * 2 + 1;
        device.interrupt_target = target;
        let context_index = usize::from(target);

        // SAFETY: контракт функции.
        unsafe {
            self.clear_input(device);
            // Добавляем слот (его `Context Entries` меняется) и нашу точку.
            self.write_context(&device.input, 0, 1, 1 | (1 << context_index));

            // Контекст слота копируется из выходного, а не собирается заново:
            // там уже лежит адрес устройства и скорость, выставленные
            // контроллером при `Address Device`, и обнулить их значило бы
            // отобрать у устройства адрес.
            for dword in 0..4 {
                let value = self.read_context(&device.context, 0, dword);
                self.write_context(&device.input, 1, dword, value);
            }
            // Кроме одного поля: число описанных контекстов должно покрывать
            // новую точку.
            let slot0 = self.read_context(&device.context, 0, 0);
            let entries = context_index as u32;
            let mut slot0 = (slot0 & !(0x1F << 27)) | (entries << 27);
            if let Some((ports, think_time)) = hub {
                // Флаг Hub, число портов, время транслятора.
                slot0 |= 1 << 26;
                let slot1 = self.read_context(&device.context, 0, 1);
                self.write_context(
                    &device.input,
                    1,
                    1,
                    (slot1 & !(0xFF << 24)) | (u32::from(ports) << 24),
                );
                let slot2 = self.read_context(&device.context, 0, 2);
                self.write_context(&device.input, 1, 2, (slot2 & !(0b11 << 16)) | (think_time << 16));
            }
            self.write_context(&device.input, 1, 0, slot0);

            let interval = endpoint_interval(speed, b_interval);
            let max_packet = u32::from(max_packet_size);
            // Тип точки 7 — Interrupt IN. `CErr = 3` — см. `address_device`.
            self.write_context(&device.input, context_index + 1, 0, u32::from(interval) << 16);
            self.write_context(
                &device.input,
                context_index + 1,
                1,
                (max_packet << 16) | (7 << 3) | (3 << 1),
            );
            let dequeue =
                device.interrupt.phys() | if device.interrupt.initial_cycle() { 1 } else { 0 };
            self.write_context(&device.input, context_index + 1, 2, dequeue as u32);
            self.write_context(&device.input, context_index + 1, 3, (dequeue >> 32) as u32);
            // Средняя длина передачи и максимальная нагрузка за интервал: для
            // точки прерываний это размер пакета.
            self.write_context(&device.input, context_index + 1, 4, max_packet | (max_packet << 16));
        }

        // SAFETY: входной контекст заполнен.
        unsafe {
            self.command_execute(Trb {
                parameter: device.input.phys().as_u64(),
                status: 0,
                control: (ring::TRB_CONFIGURE_ENDPOINT << ring::TRB_TYPE_SHIFT)
                    | (u32::from(device.slot) << 24),
            })
        }?;
        Ok(())
    }

    /// Выбрать конфигурацию, понять устройство и включить нужный протокол.
    ///
    /// Возвращает разборщик, которому достанутся отчёты.
    ///
    /// # Safety
    ///
    /// Точка прерываний должна быть уже настроена.
    unsafe fn enable_reports(
        &mut self,
        device: &mut Device,
        found: &HidInterface,
    ) -> Result<Reader, XhciError> {
        // SET_CONFIGURATION: до него устройство не отвечает ни на одном
        // интерфейсе, кроме нулевой точки. Дескриптор отчётов адресован именно
        // интерфейсу, поэтому читать его раньше этого запроса нельзя.
        // SAFETY: контракт функции.
        unsafe {
            self.control_transfer(
                device,
                [0, usb::REQ_SET_CONFIGURATION, found.configuration, 0, 0, 0, 0, 0],
                0,
                false,
            )
        }?;
        // SAFETY: устройство сконфигурировано.
        unsafe { self.enable_interface(device, found) }
    }

    /// Дескриптор отчётов, протокол и `SET_IDLE` одного интерфейса HID.
    ///
    /// # Safety
    ///
    /// Устройство сконфигурировано, буфер отчётов свободен.
    unsafe fn enable_interface(&mut self, device: &mut Device, found: &HidInterface) -> Result<Reader, XhciError> {
        // SAFETY: устройство сконфигурировано, буфер отчётов ещё свободен —
        // разборщик поставят после возврата отсюда.
        let described = unsafe { self.read_report_descriptor(device, found) };
        let (reader, boot) = choose_reader(found, &described).ok_or(XhciError::UnknownHid)?;

        // Протокол запрашивается явно, и именно тот, на котором собрались
        // читать. Запрос имеет смысл только у интерфейса с boot-подклассом: у
        // остальных протокол один, менять нечего, и устройство законно ответит
        // отказом.
        let request = usb::REQ_TYPE_CLASS | usb::REQ_RECIPIENT_INTERFACE;
        if found.boot {
            let wanted = if boot { usb::HID_PROTOCOL_BOOT } else { usb::HID_PROTOCOL_REPORT };
            // SAFETY: см. выше.
            let protocol = unsafe {
                self.control_transfer(
                    device,
                    [
                        request,
                        usb::REQ_HID_SET_PROTOCOL,
                        wanted as u8,
                        0,
                        found.interface,
                        0,
                        0,
                        0,
                    ],
                    0,
                    false,
                )
            };
            if protocol.is_err() {
                // Отказ не смертелен: устройство могло не поддерживать запрос,
                // оставаясь при этом в нужном протоколе (report — состояние по
                // умолчанию после сброса). Молчать нельзя: если отчёты потом
                // окажутся бессмыслицей, причина будет здесь.
                kprintln!(
                    "  usb         : SET_PROTOCOL({}) refused; assuming the device is in it anyway",
                    if boot { "boot" } else { "report" }
                );
            }
        }

        // SET_IDLE с нулевой длительностью означает «сообщать только об
        // изменениях». Без него клавиатура повторяет отчёт каждые несколько
        // миллисекунд, и ядро тратит время на разбор одного и того же.
        // SAFETY: см. выше.
        let idle = unsafe {
            self.control_transfer(
                device,
                [request, usb::REQ_HID_SET_IDLE, 0, 0, found.interface, 0, 0, 0],
                0,
                false,
            )
        };
        if idle.is_err() {
            kprintln!("  usb         : SET_IDLE refused; reports may repeat");
        }
        Ok(reader)
    }

    /// Прочитать и разобрать дескриптор отчётов.
    ///
    /// Неудача здесь не является отказом: у устройства с boot-подклассом
    /// остаётся запасной формат, и разбор превращается в необязательное
    /// улучшение. Поэтому функция ничего не возвращает в виде ошибки — она
    /// возвращает то, что удалось понять, и печатает это.
    ///
    /// # Safety
    ///
    /// Устройство должно быть сконфигурировано, а буфер отчётов — свободен.
    unsafe fn read_report_descriptor(
        &mut self,
        device: &mut Device,
        found: &HidInterface,
    ) -> usb_hid::Descriptor {
        if found.report_len == 0 {
            kprintln!("  usb         : the interface declares no report descriptor");
            return usb_hid::Descriptor::default();
        }

        let length = found.report_len.min(PAGE_SIZE as u16);
        // Получатель — **интерфейс**, а не устройство: дескриптор отчётов
        // принадлежит интерфейсу, и запрос к устройству вернёт отказ. Номер
        // интерфейса едет в `wIndex`, тип — в старшем байте `wValue`.
        let setup = [
            usb::REQ_DIR_IN | usb::REQ_RECIPIENT_INTERFACE,
            usb::REQ_GET_DESCRIPTOR,
            0,
            usb::DESC_REPORT,
            found.interface,
            0,
            length as u8,
            (length >> 8) as u8,
        ];
        // SAFETY: контракт функции.
        let read = match unsafe { self.control_transfer(device, setup, length, true) } {
            Ok(read) => read,
            Err(err) => {
                kprintln!("  usb         : the report descriptor could not be read: {err}");
                return usb_hid::Descriptor::default();
            }
        };

        // SAFETY: буфер выделен на страницу, читается ровно столько, сколько
        // сообщил контроллер.
        let bytes = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), read) };
        let parsed = usb_hid::parse(bytes);

        // Разобранное печатается целиком, и это не многословность. Дескриптор
        // приходит от чужого устройства, а ошибка разбора выглядит как «курсор
        // ездит наискось» — то есть как неисправная мышь. Строка ниже отвечает
        // на вопрос «что именно ядро поняло» до того, как его зададут.
        match parsed.pointer {
            Some(map) if map.is_absolute() => {
                let (min, max) = map.range();
                kprintln!(
                    "  usb         : report descriptor {read} bytes: pointer, absolute {min}..{max}, {} buttons{}",
                    map.button_count(),
                    if map.has_wheel() { ", wheel" } else { "" }
                );
            }
            Some(map) => kprintln!(
                "  usb         : report descriptor {read} bytes: pointer, relative, {} buttons{}",
                map.button_count(),
                if map.has_wheel() { ", wheel" } else { "" }
            ),
            None => {}
        }
        if let Some(map) = parsed.keyboard {
            kprintln!(
                "  usb         : report descriptor {read} bytes: keyboard, {}, {}-key array",
                if map.has_modifiers() { "modifiers" } else { "no modifiers" },
                map.key_slots()
            );
        }
        if let Some(map) = parsed.gamepad {
            kprintln!(
                "  usb         : report descriptor {read} bytes: gamepad, {} axes, {} buttons{}, report id {}",
                map.axis_count(),
                map.button_count(),
                if map.has_hat() { ", hat" } else { "" },
                map.report_id
            );
        }
        if parsed.pointer.is_none() && parsed.keyboard.is_none() && parsed.gamepad.is_none() {
            kprintln!("  usb         : report descriptor {read} bytes: nothing the kernel can use");
        }

        parsed
    }

    /// Прочитать дескриптор. Возвращает число полученных байт; данные лежат в
    /// `device.report`.
    ///
    /// # Safety
    ///
    /// Устройство должно быть адресовано.
    unsafe fn get_descriptor(
        &mut self,
        device: &mut Device,
        kind: u8,
        index: u8,
        length: u16,
    ) -> Result<usize, XhciError> {
        let setup = [
            usb::REQ_DIR_IN,
            usb::REQ_GET_DESCRIPTOR,
            index,
            kind,
            0,
            0,
            length as u8,
            (length >> 8) as u8,
        ];
        // SAFETY: контракт функции.
        unsafe { self.control_transfer(device, setup, length, true) }
    }

    /// Выполнить передачу по управляющей точке.
    ///
    /// `length` — сколько байт данных, `is_in` — направление. Данные всегда идут
    /// через `device.report`: другого буфера под управляющие передачи не нужно,
    /// а один общий делает невозможной ошибку «прочитали в буфер, который уже
    /// занят отчётом» — отчёты начинают приходить только после того, как все
    /// управляющие передачи закончены.
    ///
    /// # Safety
    ///
    /// Устройство должно быть адресовано, а кольцо точки 0 — сообщено
    /// контроллеру.
    unsafe fn control_transfer(
        &mut self,
        device: &mut Device,
        setup: [u8; 8],
        length: u16,
        is_in: bool,
    ) -> Result<usize, XhciError> {
        let last = push_control(device, setup, length, is_in);
        // SAFETY: контракт функции.
        unsafe { self.finish_control(device.slot, last, length) }
    }

    /// Управляющая передача устройству, которое уже стоит в списке: хабу или
    /// накопителю.
    ///
    /// Устройство из списка не вынимается: точка прерываний хаба в это время
    /// может завершиться, и событие должно найти устройство на месте. Данные —
    /// в начале его буфера; карта изменений хаба лежит дальше
    /// ([`HUB_STATUS_OFFSET`]).
    ///
    /// # Safety
    ///
    /// Хаб сконфигурирован.
    unsafe fn slot_control(
        &mut self,
        hub: u8,
        setup: [u8; 8],
        length: u16,
        is_in: bool,
    ) -> Result<usize, XhciError> {
        let device = self.find_mut(hub).ok_or(XhciError::NoDevice)?;
        let last = push_control(device, setup, length, is_in);
        // SAFETY: контракт функции.
        unsafe { self.finish_control(hub, last, length) }
    }

    /// Позвонить управляющей точке и дождаться события о последнем
    /// дескрипторе передачи.
    ///
    /// # Safety
    ///
    /// Дескрипторы передачи уже в кольце точки 0 этого слота.
    unsafe fn finish_control(&mut self, slot: u8, last: u64, length: u16) -> Result<usize, XhciError> {
        // SAFETY: дескрипторы записаны целиком; цель 1 — управляющая точка.
        unsafe { self.regs.ring_doorbell(slot, 1) };

        let mut timeout = Timeout::new(TRANSFER_TIMEOUT_MS);
        loop {
            // SAFETY: контракт функции.
            if let Some(event) = unsafe { self.drain_events(Some(last)) } {
                if !event.is_success() {
                    return Err(XhciError::TransferFailed { code: event.completion_code() });
                }
                // Контроллер сообщает остаток, а не переданное: сколько байт
                // **не** доехало. Для дескрипторов короткий ответ — норма, а не
                // ошибка, поэтому длина считается вычитанием.
                let residual = event.residual().min(u32::from(length));
                return Ok((u32::from(length) - residual) as usize);
            }
            if timeout.expired() {
                let (waited_ms, spun_out) = timeout.report();
                return Err(XhciError::TransferTimeout { waited_ms, spun_out });
            }
        }
    }
}

/// Записать в кольцо точки 0 дескрипторы управляющей передачи. Возвращает
/// адрес последнего — о нём придёт событие.
fn push_control(device: &mut Device, setup: [u8; 8], length: u16, is_in: bool) -> u64 {
    /// Тип передачи в дескрипторе Setup Stage: нет данных.
    const TRT_NO_DATA: u32 = 0 << 16;
    /// Данные от устройства к хосту.
    const TRT_IN: u32 = 3 << 16;
    /// Данные от хоста к устройству.
    const TRT_OUT: u32 = 2 << 16;
    /// Бит 16 дескрипторов Data/Status Stage: направление IN.
    const DIR_IN: u32 = 1 << 16;

    let trt = if length == 0 {
        TRT_NO_DATA
    } else if is_in {
        TRT_IN
    } else {
        TRT_OUT
    };

    device.ep0.push(Trb {
        // Восемь байт запроса едут в самом дескрипторе, а не по ссылке —
        // отсюда флаг `IDT`. Иначе под них понадобился бы отдельный буфер
        // DMA на каждую передачу.
        parameter: u64::from_le_bytes(setup),
        status: 8,
        control: (ring::TRB_SETUP_STAGE << ring::TRB_TYPE_SHIFT) | ring::TRB_IDT | trt,
    });

    if length > 0 {
        device.ep0.push(Trb {
            parameter: device.report.phys().as_u64(),
            status: u32::from(length),
            control: (ring::TRB_DATA_STAGE << ring::TRB_TYPE_SHIFT)
                | if is_in { DIR_IN } else { 0 },
        });
    }

    // Дескриптор состояния — единственный с флагом `IOC`: событие нужно одно,
    // о завершении всей передачи. Его направление противоположно данным (у
    // передачи без данных — IN).
    let status_in = length == 0 || !is_in;
    device.ep0.push(Trb {
        parameter: 0,
        status: 0,
        control: (ring::TRB_STATUS_STAGE << ring::TRB_TYPE_SHIFT)
            | ring::TRB_IOC
            | if status_in { DIR_IN } else { 0 },
    })
}

impl Controller {
    /// Поставить в кольцо запрос отчёта.
    ///
    /// # Safety
    ///
    /// Точка прерываний должна быть настроена.
    unsafe fn queue_reports(&mut self) {
        for index in 0..self.devices.len() {
            let Some(device) = self.devices.get_mut(index) else {
                continue;
            };
            // Пока разборщика нет, устройство ещё описывается, и его буфер занят
            // дескрипторами: запрос отчёта затёр бы их на полпути. Хаб ждёт
            // карту изменений во второй половине буфера.
            if device.queued || (device.reader.is_none() && device.hub.is_none()) {
                continue;
            }
            let offset = if device.hub.is_some() { HUB_STATUS_OFFSET } else { 0 };
            device.interrupt.push(Trb {
                parameter: device.report.phys().as_u64() + offset as u64,
                status: u32::from(device.report_len),
                control: (ring::TRB_NORMAL << ring::TRB_TYPE_SHIFT)
                    | ring::TRB_IOC
                    // Короткий пакет тоже должен породить событие: устройство
                    // вправе ответить меньше запрошенного, и без этого флага
                    // такой отчёт остался бы незамеченным.
                    | (1 << 2),
            });
            device.queued = true;
            let (slot, target) = (device.slot, device.interrupt_target);
            // SAFETY: дескриптор записан целиком до звонка.
            unsafe { self.regs.ring_doorbell(slot, target) };
        }
        // Остальные интерфейсы HID — тем же порядком.
        for index in 0..self.devices.len() {
            let slot = self.devices[index].slot;
            for extra in 0..self.devices[index].extra.len() {
                let entry = &mut self.devices[index].extra[extra];
                if entry.queued {
                    continue;
                }
                entry.interrupt.push(Trb {
                    parameter: entry.report.phys().as_u64(),
                    status: u32::from(entry.report_len),
                    control: (ring::TRB_NORMAL << ring::TRB_TYPE_SHIFT) | ring::TRB_IOC | (1 << 2),
                });
                entry.queued = true;
                let target = entry.target;
                // SAFETY: дескриптор записан целиком до звонка.
                unsafe { self.regs.ring_doorbell(slot, target) };
            }
        }
    }

    /// Разобрать событие о завершении передачи.
    fn handle_transfer_event(&mut self, event: &Trb) {
        // Слот — единственное, что отличает отчёт мыши от отчёта клавиатуры:
        // кольцо событий у контроллера одно на все устройства. Пока устройство
        // было одно, номер слота можно было не смотреть; теперь его пропуск
        // означал бы, что движение мыши разбирается как нажатие клавиш.
        let slot = event.slot_id();
        let Some(device) = self.devices.iter_mut().find(|device| device.slot == slot) else {
            return;
        };
        // Событие относится к точке прерываний? Идентификатор точки — биты 20:16
        // управляющего слова.
        let endpoint = ((event.control >> 16) & 0x1F) as u8;
        if let Some(net) = device.net.as_mut() {
            let ok = event.completion_code() == ring::COMPLETION_SUCCESS
                || event.completion_code() == ring::COMPLETION_SHORT_PACKET;
            if endpoint == net.in_target {
                if let Some(slot) = net.rx_trb.iter().position(|addr| *addr == event.parameter) {
                    net.rx_trb[slot] = 0;
                    // Ячейка с ошибкой просто свободна: её снова поставит
                    // следующий приём.
                    if ok {
                        let len = NET_SLOT - (event.residual() as usize).min(NET_SLOT);
                        net.rx_done.push_back((slot, len));
                    } else {
                        self.transfer_errors += 1;
                    }
                }
            } else if endpoint == net.out_target {
                if let Some(slot) = net.tx_trb.iter().position(|addr| *addr == event.parameter) {
                    net.tx_trb[slot] = 0;
                }
            }
            return;
        }
        if let Some(storage) = device.storage.as_mut() {
            // Завершение bulk-передачи накопителя: запоминается для того, кто
            // его ждёт, — ждущий мог и не сам разбирать кольцо.
            if endpoint == storage.in_target || endpoint == storage.out_target {
                // Any TRB of the transfer: a short packet (or an error) mid-TD
                // reports that TRB; the residual then counts the rest too. A
                // second event of the same TD (the last TRB's IOC) is ignored.
                let count = storage.td_count.min(STORAGE_TD_MAX);
                if let Some(k) = storage.td[..count].iter().position(|(addr, _)| *addr == event.parameter) {
                    if !storage.td_closed {
                        storage.td_closed = true;
                        let after: u32 = storage.td[k + 1..count].iter().map(|(_, len)| *len).sum();
                        storage.done = Some((event.completion_code(), event.residual() + after));
                    }
                }
            }
            return;
        }
        if let Some(entry) = device.extra.iter_mut().find(|entry| entry.target == endpoint) {
            entry.queued = false;
            if !event.is_success() {
                self.transfer_errors += 1;
                return;
            }
            let received = usize::from(entry.report_len)
                - (event.residual() as usize).min(usize::from(entry.report_len));
            // SAFETY: буфер выделен на страницу, передача завершена.
            let report = unsafe { core::slice::from_raw_parts(entry.report.as_ptr::<u8>(), received) };
            entry.reader.handle_report(report);
            return;
        }
        if endpoint != device.interrupt_target {
            return;
        }

        device.queued = false;
        if !event.is_success() {
            // Счётчик, а не восстановление, и об этом стоит сказать прямо. Часть
            // кодов завершения (в первую очередь Stall) означает, что точка
            // остановлена, и новый дескриптор в её кольце контроллер исполнять не
            // станет, пока не придёт команда `Reset Endpoint`. Реализовать её
            // несложно, но проверить нечем: ни QEMU, ни живая клавиатура на
            // boot-протоколе так не отвечают, а восстановление, которое ни разу
            // не исполнялось, — это не восстановление. Ошибки видны в `usb`.
            self.transfer_errors += 1;
            return;
        }

        let received = (u32::from(device.report_len) - event.residual().min(u32::from(device.report_len))) as usize;
        if let Some(hub) = device.hub.as_mut() {
            // Карта изменений хаба: разбирать её здесь нельзя (запросы к
            // хабу — это управляющие передачи), только запомнить и поставить
            // признак, по которому задача сверит порты.
            // SAFETY: буфер выделен на страницу, карта — не длиннее 4 байт.
            let bytes = unsafe {
                core::slice::from_raw_parts(device.report.as_ptr::<u8>().add(HUB_STATUS_OFFSET), received)
            };
            for (index, byte) in bytes.iter().enumerate() {
                hub.changed |= u32::from(*byte) << (8 * index);
            }
            self.ports_changed = true;
            return;
        }
        // SAFETY: буфер отчёта выделен на страницу; читается ровно столько, сколько
        // сообщил контроллер. `volatile` не нужен — передача уже завершена, и
        // содержимое больше не меняется, а отображение некешируемое.
        let report = unsafe { core::slice::from_raw_parts(device.report.as_ptr::<u8>(), received) };
        if let Some(reader) = device.reader.as_mut() {
            reader.handle_report(report);
            // Answers of an Xbox pad (acks, "power on" again after it
            // re-announced itself) go out at once.
            let slot = device.slot;
            while let Some(packet) = reader.take_output() {
                if let Some(pipe) = device.out.as_mut() {
                    pipe.send(&self.regs, slot, &packet);
                }
            }
        }
    }

    /// Перевести контроллер с опроса на прерывания.
    ///
    /// Путь выбирается в порядке предпочтения: MSI-X, MSI, линия `INTx` (фаза
    /// 68k). У xHCI VirtualBox (`8086:1e31`, как у Intel 7-й серии) MSI-X нет
    /// вовсе, и до 68k он оставался на опросе сто раз в секунду.
    ///
    /// Порядок здесь важнее обычного, и он такой: сперва обработчик и адреса
    /// для подтверждения, потом путь доставки, и только затем разрешение у
    /// самого контроллера. Обратный порядок означал бы прерывание, которому
    /// некуда прийти, — а для уровневой линии ещё и не снятое никем.
    ///
    /// Молчит, если ни один путь не сложился: тогда драйвер остаётся на опросе,
    /// и об этом сообщает [`Controller::summary`]. Отказываться от работающей
    /// клавиатуры из-за отсутствия прерываний было бы странно.
    ///
    /// # Safety
    ///
    /// Контроллер должен быть запущен, а кольцо событий — рабочим: прерывание
    /// может прийти немедленно после последней записи.
    unsafe fn enable_interrupts(&mut self) {
        let (status, iman) = self.regs.interrupt_registers();
        let ack = &ACK[self.index];
        ack.status.store(status, Ordering::Release);
        ack.iman.store(iman, Ordering::Release);

        // SAFETY: контракт функции.
        let delivery = unsafe {
            if self.device.msix().is_some() {
                self.enable_msix()
            } else if self.device.msi().is_some() {
                self.enable_msi()
            } else {
                self.enable_intx()
            }
        };
        let Some(delivery) = delivery else {
            return;
        };
        ack.delivery.store(delivery as u8, Ordering::Release);

        // Разрешение у контроллера — двумя битами в разных регистрах: у
        // прерывателя и общий. Нужны оба; забытый второй выглядит как
        // «прерывания настроены, но не приходят».
        // SAFETY: контракт функции.
        unsafe {
            self.regs
                .write_interrupter32(0, regs::IR_IMAN, regs::IMAN_INTERRUPT_ENABLE);
            let command = self.regs.read_op32(regs::OP_USBCMD);
            self.regs.write_op32(regs::OP_USBCMD, command | regs::USBCMD_INTE);
        }
    }

    /// MSI-X: вектор 0 таблицы.
    ///
    /// # Safety
    ///
    /// См. [`Controller::enable_interrupts`].
    unsafe fn enable_msix(&mut self) -> Option<Delivery> {
        let msix = self.device.msix()?;
        let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
            kprintln!("  xhci        : no MSI target on this machine; events will be polled");
            return None;
        };
        let Some(bar) = self.device.memory_bar(msix.bir) else {
            kprintln!("  xhci        : MSI-X table lives in BAR{} which is empty", msix.bir);
            return None;
        };

        // Таблица лежит в том же BAR, что и регистры, но не обязана: смещение
        // берётся из самой возможности, а не предполагается нулевым.
        let table_page = crate::mm::PhysAddr::new(bar.as_u64() + u64::from(msix.table_offset));
        // SAFETY: адрес получен из BAR устройства; окну нужна Device-семантика,
        // как и остальным его регистрам.
        let table = match unsafe { map_bar(table_page) } {
            Ok(table) => table,
            Err(err) => {
                kprintln!("  xhci        : cannot map the MSI-X table ({err:?}); events will be polled");
                return None;
            }
        };

        // SAFETY: таблица отображена, индекс 0 существует всегда (векторов не
        // бывает ноль), обработчик уже стоит — на x86-64 он в IDT с загрузки, на
        // AArch64 его поставил `alloc_msi`.
        unsafe { self.device.set_msix_vector(&msix, table, 0, address, data) };
        kprintln!(
            "  xhci        : MSI-X vector 0 -> {address:#018x} data {data:#x}, {} vectors available",
            msix.vectors
        );
        Some(Delivery::MsiX)
    }

    /// MSI: одно сообщение, как у AHCI.
    ///
    /// # Safety
    ///
    /// См. [`Controller::enable_interrupts`].
    unsafe fn enable_msi(&mut self) -> Option<Delivery> {
        let msi = self.device.msi()?;
        let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
            kprintln!("  xhci        : no MSI target on this machine; events will be polled");
            return None;
        };
        // SAFETY: возможность получена от этого же устройства, обработчик
        // поставлен `alloc_msi` выше.
        unsafe { self.device.set_msi_vector(&msi, address, data) };
        kprintln!("  xhci        : no MSI-X; MSI -> {address:#018x} data {data:#x}");
        Some(Delivery::Msi)
    }

    /// Линия `INTx` — уровневая и, возможно, общая с соседями.
    ///
    /// Признаки, оставшиеся с запуска, снимаются до разрешения линии: иначе
    /// уровень поднялся бы за событие, которого задача ещё не ждёт. Сам
    /// контроллер не поднимет линию, пока не разрешён `IMAN.IE` — это делает
    /// вызывающий после возврата.
    ///
    /// # Safety
    ///
    /// См. [`Controller::enable_interrupts`].
    unsafe fn enable_intx(&mut self) -> Option<Delivery> {
        // SAFETY: контракт функции.
        unsafe {
            self.regs.write_op32(regs::OP_USBSTS, regs::USBSTS_EVENT_INTERRUPT);
            self.regs
                .write_interrupter32(0, regs::IR_IMAN, regs::IMAN_INTERRUPT_PENDING);
        }
        let Some(gsi) = crate::irq::routing::request(&self.device, on_interrupt) else {
            kprintln!("  xhci        : no MSI-X, no MSI and no interrupt line known; events will be polled");
            return None;
        };
        kprintln!("  xhci        : no MSI-X or MSI; INTx on GSI {gsi}");
        Some(Delivery::Intx)
    }

    /// Разобрать накопившиеся события и снова запросить отчёты.
    ///
    /// Вызывается из задачи — по прерыванию или по часам.
    pub fn service(&mut self) {
        self.services += 1;
        // SAFETY: окно регистров отображено на всё время жизни контроллера.
        unsafe {
            self.drain_events(None);
            self.queue_reports();
        }
    }

    /// Не изменился ли состав портов с прошлой сверки.
    ///
    /// Дёшево (чтение одного регистра на порт) и сознательно дублирует событие
    /// об изменении состояния порта: событие может не дойти — например, потому
    /// что прерывания от контроллера на этой машине не работают вовсе и кольцо
    /// разбирается опросом с задержкой, — а маска не соврёт никогда.
    ///
    /// # Safety
    ///
    /// Окно регистров должно быть отображено.
    unsafe fn ports_differ(&mut self, compare_mask: bool) -> bool {
        // Признак от события проверяется первым и без всяких условий: он уже
        // стоит, читать ради него регистры незачем, а отложить его до срока
        // сверки значит потерять — сверка обнулит маску и разницы не увидит.
        if self.ports_changed {
            return true;
        }
        if !compare_mask {
            return false;
        }
        // Срок повтора отказавшего порта (14.12): на тихой шине ни события,
        // ни разницы маски не будет, и без этой проверки порт, не
        // поднявшийся один раз, ждал бы, пока на шине что-нибудь случится.
        let now = crate::time::uptime_ms();
        let connected = self.connected;
        if self.failed_ports.iter().any(|(port, retry_at, _)| {
            now >= *retry_at && connected & 1u32.checked_shl(u32::from(*port) - 1).unwrap_or(0) != 0
        }) {
            return true;
        }
        let known = self.connected;
        // SAFETY: контракт функции.
        known != unsafe { self.connected_mask() }
    }

    /// Сводка для диагностики: устройства, отчёты, события, ошибки.
    #[must_use]
    pub fn summary(&self) -> Summary {
        let mut reports = 0;
        for device in &self.devices {
            reports += device.reader.as_ref().map_or(0, Reader::reports);
            reports += device.extra.iter().map(|entry| entry.reader.reports()).sum::<u64>();
        }
        let mut attached = [Attached::default(); usb::ATTACHED_MAX];
        let functions = || self.devices.iter().filter(|device| device.hub.is_none());
        // По записи на интерфейс: второй интерфейс HID — своя строка; у
        // комбайна на одном интерфейсе (03.12) — по строке на функцию.
        // Straight into the array: the summary is asked where nothing may be
        // allocated.
        let mut filled = 0usize;
        let mut entries = |entry: Attached| {
            if let Some(slot) = attached.get_mut(filled) {
                *slot = entry;
                filled += 1;
            }
        };
        for device in functions() {
            let line = |kind: &'static str, descriptor: u16, interface: u8| Attached {
                port: device.port,
                vendor: device.identity.0,
                product: device.identity.1,
                kind,
                descriptor,
                interface,
                interfaces: device.interface.1,
            };
            match (&device.reader, &device.storage) {
                (Some(reader), _) => {
                    for kind in reader.kinds().into_iter().flatten() {
                        entries(line(kind, device.described_by, device.interface.0));
                    }
                }
                (None, Some(_)) => entries(line("storage", 0, device.interface.0)),
                (None, None) if device.net.is_some() => entries(line("net", 0, device.interface.0)),
                // The first interface was unreadable but others work: they
                // speak for the device.
                (None, None) if !device.extra.is_empty() => {}
                (None, None) => entries(line("unknown", 0, device.interface.0)),
            }
            for entry in &device.extra {
                for kind in entry.reader.kinds().into_iter().flatten() {
                    entries(line(kind, entry.described_by, entry.interface));
                }
            }
        }

        let count = |want: u8| {
            self.devices
                .iter()
                .map(|device| {
                    usize::from(device.reader.as_ref().is_some_and(|r| r.has(want)))
                        + device.extra.iter().filter(|entry| entry.reader.has(want)).count()
                })
                .sum::<usize>()
        };
        let keyboards = count(usb::PROTOCOL_KEYBOARD);
        let mice = count(usb::PROTOCOL_MOUSE);
        Summary {
            devices: functions().count(),
            hubs: self.devices.len() - functions().count(),
            keyboards,
            mice,
            occupied: self.occupied,
            last_error: self.last_error,
            attached,
            slot: functions().next().map_or(0, |device| device.slot),
            port: functions().next().map_or(0, |device| device.port),
            reports,
            events: self.events_seen,
            errors: self.transfer_errors,
            event_floods: self.event_floods,
            interrupts: ACK[self.index].count.load(Ordering::Relaxed),
            delivery: self.delivery().name(),
            controllers: 1,
            services: self.services,
        }
    }
}

/// Что драйвер сообщает о себе наружу.
///
/// Структура, а не кортеж из шести чисел: с появлением второго устройства
/// читать `summary().3` стало нельзя без подглядывания в объявление.
#[derive(Clone, Copy, Debug, Default)]
pub struct Summary {
    /// Сколько устройств поднято, не считая хабов.
    pub devices: usize,
    /// Сколько хабов пройдено (фаза 68l).
    pub hubs: usize,
    /// Сколько из них разбираются как клавиатуры.
    ///
    /// Отдельно от [`Summary::devices`] потому, что «устройство поднялось» и
    /// «устройство опознано тем, чем оно является» — разные утверждения, и
    /// расхождение между ними это самый частый отказ на чужой машине.
    pub keyboards: usize,
    /// Сколько из них разбираются как указатели.
    pub mice: usize,
    /// Сколько корневых портов заняты. Больше, чем [`Summary::devices`], —
    /// значит устройство на порту есть, а поднять его не удалось.
    pub occupied: usize,
    /// Чем закончилась последняя неудачная попытка: порт, шаг и ошибка.
    /// `None` — неудач не было.
    pub last_error: Option<(u8, Stage, XhciError)>,
    /// По записи на поднятое устройство, в порядке портов.
    ///
    /// Массив, а не вектор: сводку спрашивают в том числе из мест, где нельзя
    /// выделять память, и четырёх записей хватает — столько же слотов драйвер
    /// просит у контроллера.
    pub attached: [Attached; usb::ATTACHED_MAX],
    /// Слот первого из них.
    pub slot: u8,
    /// Порт первого из них.
    pub port: u8,
    /// Сколько отчётов разобрано суммарно.
    pub reports: u64,
    /// Сколько событий пришло от контроллера.
    pub events: u64,
    /// Сколько передач завершилось ошибкой.
    pub errors: u64,
    /// Сколько раз разбор кольца событий упёрся в предел за один проход.
    /// Отличное от нуля значение — признак, ради которого предел и введён.
    pub event_floods: u64,
    /// Сколько прерываний пришло от контроллера. Ноль при работающей
    /// клавиатуре означает, что события забирает опрос.
    pub interrupts: u64,
    /// Каким путём: `MSI-X`, `MSI`, `INTx`, `polled`; у нескольких
    /// контроллеров с разными путями — `mixed`.
    pub delivery: &'static str,
    /// Сколько контроллеров xHCI поднято (фаза 68m).
    pub controllers: usize,
    /// Сколько раз задача просыпалась разбирать кольцо.
    pub services: u64,
}

/// Вернуть память устройства.
///
/// Память возвращается **после** освобождения слота, и порядок здесь не
/// формальность: пока слот жив, контроллер вправе читать контекст устройства и
/// его кольца. Вернув буферы раньше, мы отдали бы их следующему просителю, а
/// контроллер продолжал бы разбирать дескрипторы в чужой памяти.
///
/// # Safety
///
/// Слот устройства освобождён, дверной звонок ему больше не звонит, и никаких
/// дескрипторов в его кольцах не осталось.
unsafe fn free_device(device: &Device) {
    // SAFETY: контракт функции.
    unsafe {
        dma::free(&device.context);
        dma::free(&device.input);
        dma::free(device.ep0.buffer());
        dma::free(device.interrupt.buffer());
        dma::free(&device.report);
        if let Some(storage) = &device.storage {
            dma::free(storage.bulk_in.buffer());
            dma::free(storage.bulk_out.buffer());
            dma::free(&storage.data);
            if let Some((base, frames)) = storage.big {
                crate::mm::frame::with(|f| f.free_contiguous(base, frames));
            }
        }
        for entry in &device.extra {
            dma::free(entry.interrupt.buffer());
            dma::free(&entry.report);
        }
        if let Some(net) = &device.net {
            dma::free(net.bulk_in.buffer());
            dma::free(net.bulk_out.buffer());
            dma::free(&net.rx);
            dma::free(&net.tx);
        }
        if let Some(out) = &device.out {
            dma::free(out.ring.buffer());
            dma::free(&out.buffer);
        }
    }
}

/// Все интерфейсы HID конфигурации: первый и остальные.
fn hid_interfaces(bytes: &[u8]) -> Result<Described, XhciError> {
    let found = usb::find_hid(bytes).ok_or(XhciError::NoHid)?;
    let others = (1..found.interfaces).filter_map(|index| usb::find_hid_nth(bytes, index)).collect();
    Ok(Described::Hid(found, others))
}

/// Найти в конфигурации сетевую функцию: RNDIS или CDC ECM (фаза 68p).
///
/// Управляющий интерфейс опознаётся по классу: RNDIS — `E0/01/03` (так у
/// Android) или `02/02/FF` (так у Windows-устройств), ECM — `02/06`. Интерфейс
/// данных (`0A`) — из описателя Union, а без него — следующий за управляющим;
/// берётся его альтернатива с двумя bulk-точками.
fn find_net(bytes: &[u8]) -> Option<NetInterface> {
    let configuration = *bytes.get(5)?;
    let mut at = 0;
    let mut control: Option<(u8, NetProtocol)> = None;
    let mut union_data: Option<u8> = None;
    let mut mac_string = 0;
    // Текущий интерфейс: номер, альтернатива, класс.
    let mut current = (0u8, 0u8, 0u8);
    // Найденные альтернативы данных: интерфейс, альтернатива, точки.
    let mut data: Vec<(u8, u8, Option<(u8, u16)>, Option<(u8, u16)>)> = Vec::new();
    while at + 2 <= bytes.len() {
        let length = usize::from(bytes[at]);
        if length < 2 || at + length > bytes.len() {
            break;
        }
        match bytes[at + 1] {
            usb::DESC_INTERFACE if length >= 9 => {
                let (number, alt) = (bytes[at + 2], bytes[at + 3]);
                let (class, subclass, protocol) = (bytes[at + 5], bytes[at + 6], bytes[at + 7]);
                current = (number, alt, class);
                if control.is_none() {
                    control = match (class, subclass, protocol) {
                        (0xE0, 0x01, 0x03) | (0x02, 0x02, 0xFF) => Some((number, NetProtocol::Rndis)),
                        (0x02, 0x06, _) => Some((number, NetProtocol::Ecm)),
                        _ => None,
                    };
                }
                if class == 0x0A {
                    data.push((number, alt, None, None));
                }
            }
            // Описатели класса CDC внутри управляющего интерфейса.
            0x24 if length >= 5 && control.is_some_and(|(number, _)| number == current.0) => match bytes[at + 2] {
                0x06 => union_data = union_data.or(Some(bytes[at + 4])),
                0x0F => mac_string = bytes[at + 3],
                _ => {}
            },
            usb::DESC_ENDPOINT if length >= 7 && current.2 == 0x0A && bytes[at + 3] & 0b11 == 2 => {
                let address = bytes[at + 2];
                let packet = u16::from_le_bytes([bytes[at + 4], bytes[at + 5]]) & 0x7FF;
                if let Some(last) = data.last_mut() {
                    if address & 0x80 != 0 {
                        last.2 = last.2.or(Some((address, packet)));
                    } else {
                        last.3 = last.3.or(Some((address, packet)));
                    }
                }
            }
            _ => {}
        }
        at += length;
    }
    let (control, protocol) = control?;
    let wanted = union_data.unwrap_or(control + 1);
    let &(number, alt, bulk_in, bulk_out) =
        data.iter().find(|(number, _, i, o)| *number == wanted && i.is_some() && o.is_some())?;
    let ((bulk_in, in_packet), (bulk_out, out_packet)) = (bulk_in?, bulk_out?);
    Some(NetInterface {
        protocol,
        configuration,
        control,
        data: number,
        data_alt: alt,
        bulk_in,
        bulk_out,
        in_packet,
        out_packet,
        mac_string,
    })
}

/// Найти в конфигурации интерфейс накопителя Bulk-Only и его bulk-точки.
pub(super) fn find_storage(bytes: &[u8]) -> Option<StorageInterface> {
    let configuration = *bytes.get(5)?;
    let mut at = 0;
    let mut inside = None;
    let (mut bulk_in, mut bulk_out) = (None, None);
    while at + 2 <= bytes.len() {
        let length = usize::from(bytes[at]);
        if length < 2 || at + length > bytes.len() {
            return None;
        }
        match bytes[at + 1] {
            usb::DESC_INTERFACE if length >= 9 => {
                if inside.is_some() && bulk_in.is_some() && bulk_out.is_some() {
                    break;
                }
                let matches = bytes[at + 5] == CLASS_STORAGE
                    && bytes[at + 6] == SUBCLASS_SCSI
                    && bytes[at + 7] == PROTOCOL_BULK_ONLY;
                inside = matches.then_some(bytes[at + 2]);
                bulk_in = None;
                bulk_out = None;
            }
            // Точка типа bulk (биты 1:0 атрибутов — 2).
            usb::DESC_ENDPOINT if length >= 7 && inside.is_some() && bytes[at + 3] & 0b11 == 2 => {
                let address = bytes[at + 2];
                let packet = u16::from_le_bytes([bytes[at + 4], bytes[at + 5]]) & 0x7FF;
                if address & 0x80 != 0 {
                    bulk_in = bulk_in.or(Some((address, packet)));
                } else {
                    bulk_out = bulk_out.or(Some((address, packet)));
                }
            }
            _ => {}
        }
        at += length;
    }
    let ((bulk_in, in_packet), (bulk_out, out_packet)) = (bulk_in?, bulk_out?);
    Some(StorageInterface {
        configuration,
        interface: inside?,
        bulk_in,
        bulk_out,
        in_packet,
        out_packet,
    })
}

/// Найти в конфигурации хаба его точку прерываний IN (карта изменений).
fn find_hub_endpoint(bytes: &[u8]) -> Option<HubInterface> {
    let configuration = *bytes.get(5)?;
    let mut at = 0;
    while at + 2 <= bytes.len() {
        let length = usize::from(bytes[at]);
        if length < 2 || at + length > bytes.len() {
            return None;
        }
        // Первая точка — у альтернативы 0, с одним транслятором.
        if bytes[at + 1] == usb::DESC_ENDPOINT && length >= 7 && bytes[at + 2] & 0x80 != 0 {
            return Some(HubInterface {
                configuration,
                endpoint: bytes[at + 2] & 0x0F,
                max_packet_size: u16::from_le_bytes([bytes[at + 4], bytes[at + 5]]) & 0x7FF,
                interval: bytes[at + 6],
            });
        }
        at += length;
    }
    None
}

/// Перевести `bInterval` из дескриптора в поле `Interval` контекста точки.
///
/// Контроллер всегда считает интервал показателем двойки от 125 микросекунд:
/// период равен `2^Interval * 125 мкс`. А вот `bInterval` в дескрипторе значит
/// разное в зависимости от скорости — и это не тонкость, а место, где легко
/// ошибиться в восемь раз в любую сторону:
///
/// * у low- и full-speed это **число миллисекунд** (1..255), поэтому показатель
///   получается как `3 + log2(bInterval)`: 2³ · 125 мкс и есть 1 мс;
/// * у high-speed и выше `bInterval` **сам является показателем**, но отсчёт у
///   него с единицы, а не с нуля, — отсюда вычитание.
const fn endpoint_interval(speed: u32, b_interval: u8) -> u8 {
    match speed {
        regs::SPEED_HIGH | regs::SPEED_SUPER => b_interval.saturating_sub(1),
        _ => {
            let ms = if b_interval == 0 { 1 } else { b_interval };
            3 + log2_floor(ms as u32) as u8
        }
    }
}

/// Период опроса точки в микросекундах — только для диагностики.
const fn interval_micros(interval: u8) -> u32 {
    // Сдвиг ограничен: поле шестибитное по спецификации, но приходит из
    // дескриптора устройства, а сдвиг на 32 и больше — это паника.
    let interval = if interval > 15 { 15 } else { interval };
    125u32 << (interval as u32)
}

/// Целая часть двоичного логарифма.
const fn log2_floor(value: u32) -> u32 {
    if value == 0 { 0 } else { 31 - value.leading_zeros() }
}

/// Отобразить окно регистров контроллера.
///
/// Окно xHCI занимает больше страницы: блок Runtime у QEMU лежит по смещению
/// `0x600`, а массив дверных звонков — по `0x800`, но на реальных контроллерах
/// смещения доходят до десятков килобайт. Отображаются 64 КиБ — столько
/// спецификация отводит под весь набор регистров вместе с расширенными
/// возможностями.
///
/// # Safety
///
/// Ядро должно исполняться на собственных таблицах страниц.
unsafe fn map_bar(bar: PhysAddr) -> Result<usize, MapError> {
    /// Сколько отображать под регистры контроллера.
    const WINDOW: usize = 64 * 1024;

    let page = bar.page_align_down();
    let virt = page.to_direct_map();
    let flags = crate::mm::PageFlags::READ | crate::mm::PageFlags::WRITE | crate::mm::PageFlags::DEVICE;
    // SAFETY: условия делегированы вызывающему; прямое отображение взаимно
    // однозначно, поэтому эти адреса не могут пересечься с кодом или стеком.
    unsafe { crate::arch::map_active(virt, page, WINDOW, flags) }?;
    Ok(virt.as_usize() + (bar.as_u64() - page.as_u64()) as usize)
}

/// Контроллеры, которыми ядро распоряжается (фаза 68m: все, а не первый).
///
/// Глобальное состояние здесь неизбежно: опрос делает задача, а поднимает
/// контроллеры код запуска, и передать владение между ними нечем — задачи
/// принимают только `fn()`.
static CONTROLLERS: crate::sync::SpinLock<Vec<Controller>> = crate::sync::SpinLock::new(Vec::new());

/// Сколько контроллеров ядро готово поднять.
const CONTROLLERS_MAX: usize = 4;

/// Адреса поднятых контроллеров на шине — для переписи устройств. Отдельно от
/// [`CONTROLLERS`], которые на время перечисления портов вынимаются целиком.
static DRIVEN: crate::sync::SpinLock<Vec<pci::Address>> = crate::sync::SpinLock::new(Vec::new());

/// Поднять контроллеры и устройства на них. Возвращает `true`, если нашлись
/// клавиатура или указатель.
///
/// Печатает всё, что узнала по дороге: без этого отладка драйвера, половина
/// шагов которого не даёт признаков отказа, невозможна.
///
/// # Safety
///
/// См. [`Controller::init`]. Дополнительно: вызывать **не** удерживая ни один
/// [`crate::sync::SpinLock`]. Внутри есть ожидания по таймеру, а лок держится с
/// запрещёнными прерываниями — то есть счётчик тиков не сдвинется, и ожидание
/// превратится в почти вечное.
pub unsafe fn init(rsdp: u64) -> bool {
    // SAFETY: контракт функции.
    let (found, intel_ehci) = match unsafe { Controller::find_all(rsdp) } {
        Ok(found) => found,
        Err(err) => {
            kprintln!("  xhci        : unavailable: {err}");
            return false;
        }
    };
    if found.len() > CONTROLLERS_MAX {
        kprintln!(
            "  xhci        : {} controllers; only the first {CONTROLLERS_MAX} are brought up",
            found.len()
        );
    }

    let mut controllers = Vec::new();
    let (mut keyboard, mut mouse) = (false, false);
    for device in found.into_iter().take(CONTROLLERS_MAX) {
        // Отказ одного контроллера не отменяет остальные: клавиатура может
        // висеть как раз на следующем.
        // SAFETY: контракт функции.
        let mut controller = match unsafe { Controller::init(device, controllers.len()) } {
            Ok(controller) => controller,
            Err(err) => {
                kprintln!("  xhci        : {}: unavailable: {err}", device.address);
                // The firmware may have routed shared ports to this xHCI
                // already ("Smart Auto"): give them back to EHCI, which is
                // brought up next, as Linux does when xhci-hcd goes away.
                // SAFETY: the configuration space is mapped by the bus walk.
                unsafe { release_intel_ports(&device, intel_ehci) };
                continue;
            }
        };
        // 21.12: Intel 7/8/9-series - the USB 2.0 lines and the SuperSpeed
        // terminations of the shared ports to this xHCI, before the ports
        // are enumerated (and before EHCI starts).
        // SAFETY: the controller is up; the configuration space is mapped.
        if unsafe { route_intel_ports(&device, intel_ehci) } {
            // The devices on the moved ports disconnect from EHCI and connect
            // here: give them the debounce time before the port scan.
            sleep_ms(INTEL_ROUTE_SETTLE_MS);
        }
        // SAFETY: контроллер работает.
        //
        // Контроллер остаётся поднятым, даже если ничего не нашлось, и это не
        // упрямство: он продолжает складывать в кольцо события об изменении
        // портов, то есть остаётся способом узнать о подключении устройства
        // позже.
        let (k, m) = unsafe { controller.attach_devices() };
        keyboard |= k;
        mouse |= m;
        controllers.push(controller);
    }
    if controllers.is_empty() {
        return false;
    }
    if controllers.len() > 1 {
        kprintln!("  xhci        : {} controllers brought up", controllers.len());
    }
    if !keyboard && !mouse {
        kprintln!("  usb         : no boot-protocol device on any root port");
    }

    let sources = input::sources();
    input::set_sources(input::Sources {
        keyboard: sources.keyboard || keyboard,
        mouse: sources.mouse || mouse,
        ..sources
    });
    *DRIVEN.lock() = controllers.iter().map(|c| c.device.address).collect();
    *CONTROLLERS.lock() = controllers;
    super::storage::settle();
    super::net::settle();
    keyboard || mouse
}

/// Ведёт ли драйвер контроллер с этим адресом — для переписи устройств.
#[must_use]
pub fn drives(address: pci::Address) -> bool {
    DRIVEN.lock().contains(&address)
}

/// Ярлык источника прерывания для планировщика.
///
/// Число произвольное и ничего не значит снаружи: [`crate::sched::Wait::Irq`]
/// различает источники, а не адресует их. Важно лишь, что обработчик и задача
/// договорились об одном и том же.
const IRQ_SOURCE: u32 = crate::irq::source::XHCI;

/// Пришло ли прерывание с тех пор, как задача в последний раз разбирала кольцо.
///
/// Признак нужен именно как признак, а не как счётчик: задача разбирает **все**
/// накопившиеся события всех контроллеров за один проход, и три прерывания
/// подряд означают ровно то же, что одно, — «сходи посмотри».
static EVENT_PENDING: AtomicBool = AtomicBool::new(false);

/// Что обработчику прерывания нужно знать о контроллере, не беря его лок.
struct Ack {
    /// Адрес `USBSTS`; ноль — прерывания не настраивались.
    status: AtomicUsize,
    /// Адрес `IMAN` прерывателя 0.
    iman: AtomicUsize,
    /// Каким путём приходят прерывания: [`Delivery`] числом.
    delivery: AtomicU8,
    /// Сколько прерываний пришло. Единственное, чем «работает по
    /// прерываниям» отличается от «работает по опросу» на взгляд снаружи, —
    /// поэтому счётчик и печатается.
    count: AtomicU64,
}

impl Ack {
    const fn new() -> Self {
        Self {
            status: AtomicUsize::new(0),
            iman: AtomicUsize::new(0),
            delivery: AtomicU8::new(Delivery::Polled as u8),
            count: AtomicU64::new(0),
        }
    }
}

/// По записи на контроллер, в порядке списка.
static ACK: [Ack; CONTROLLERS_MAX] = [Ack::new(), Ack::new(), Ack::new(), Ack::new()];

/// Путь прерываний от контроллера.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum Delivery {
    /// Прерываний нет, кольцо разбирается по часам.
    Polled = 0,
    MsiX = 1,
    Msi = 2,
    /// Уровневая линия через I/O APIC или GIC.
    Intx = 3,
}

impl Delivery {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => Self::MsiX,
            2 => Self::Msi,
            3 => Self::Intx,
            _ => Self::Polled,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Polled => "polled",
            Self::MsiX => "MSI-X",
            Self::Msi => "MSI",
            Self::Intx => "INTx",
        }
    }
}

impl Controller {
    fn delivery(&self) -> Delivery {
        Delivery::from_u8(ACK[self.index].delivery.load(Ordering::Acquire))
    }
}

impl Summary {
    /// Сложить сводки двух контроллеров.
    fn merge(mut self, other: Self) -> Self {
        let mut free = self.attached.iter_mut().filter(|entry| entry.port == 0);
        for entry in other.attached.iter().filter(|entry| entry.port != 0) {
            match free.next() {
                Some(slot) => *slot = *entry,
                None => break,
            }
        }
        if self.devices == 0 {
            self.slot = other.slot;
            self.port = other.port;
        }
        if other.last_error.is_some() {
            self.last_error = other.last_error;
        }
        if self.delivery != other.delivery {
            self.delivery = "mixed";
        }
        self.devices += other.devices;
        self.hubs += other.hubs;
        self.keyboards += other.keyboards;
        self.mice += other.mice;
        self.occupied += other.occupied;
        self.reports += other.reports;
        self.events += other.events;
        self.errors += other.errors;
        self.event_floods += other.event_floods;
        self.interrupts += other.interrupts;
        self.services += other.services;
        self.controllers += other.controllers;
        self
    }
}

/// Сводка по всем контроллерам списка.
fn total(list: &[Controller]) -> Option<Summary> {
    let mut iter = list.iter();
    let first = iter.next()?.summary();
    Some(iter.fold(first, |acc, controller| acc.merge(controller.summary())))
}

/// How long the devices of ports just moved from EHCI take to show up here.
const INTEL_ROUTE_SETTLE_MS: u64 = 250;

/// Program Interface EHCI (for the look-around of [`Controller::find_all`]).
const PROG_IF_EHCI: u8 = 0x20;

/// Subsystem vendor and device of a PCI function (config `0x2C`).
fn subsystem(device: &pci::Device) -> (u16, u16) {
    let value = device.config32(0x2C);
    (value as u16, (value >> 16) as u16)
}

/// Intel 7/8/9-series (21.12, Sony VAIO of a friend: no USB stick seen):
/// route the shared ports to this xHCI, as Linux
/// `usb_enable_intel_xhci_ports()` - `USB3_PSSEN` from `USB3PRM`, `XUSB2PR`
/// from `XUSB2PRM`; the decision is [`usb_hid::intel::plan`]. Every step is
/// logged: the routing is the first thing to read in a report from such a
/// laptop. Returns whether a port moved.
///
/// # Safety
///
/// The configuration space of `device` is mapped; the xHCI is up.
unsafe fn route_intel_ports(device: &pci::Device, intel_ehci: bool) -> bool {
    use usb_hid::intel::{self, Routing};
    let (usb3prm, xusb2prm) = if device.vendor == intel::VENDOR_INTEL {
        (device.config32(intel::USB3PRM), device.config32(intel::XUSB2PRM))
    } else {
        (0, 0)
    };
    let sub = subsystem(device);
    let chipset = intel::chipset(device.device).unwrap_or("Intel");
    match intel::plan(device.vendor, sub, intel_ehci, usb3prm, xusb2prm) {
        Routing::NotIntel => false,
        Routing::NoEhci => {
            if intel::chipset(device.device).is_some() {
                kprintln!("  usb         : {chipset} xHCI without an Intel EHCI: all ports are the xHCI's");
            }
            false
        }
        Routing::SonyVaioT => {
            kprintln!(
                "  usb         : {chipset}, subsystem {:04x}:{:04x} (Sony VAIO T): the ports cannot be switched, USB 2.0 stays on EHCI",
                sub.0,
                sub.1
            );
            false
        }
        Routing::NoAnswer => {
            kprintln!("  usb         : {chipset}: the port routing registers read {usb3prm:#x}/{xusb2prm:#x}; left alone");
            false
        }
        Routing::Switch { usb3, usb2 } => {
            let (ss_before, hs_before) = (device.config32(intel::USB3_PSSEN), device.config32(intel::XUSB2PR));
            // SAFETY: the registers of Intel's xHCI, written as Linux does.
            unsafe {
                device.write_config32(intel::USB3_PSSEN, usb3);
                device.write_config32(intel::XUSB2PR, usb2);
            }
            let (ss_after, hs_after) = (device.config32(intel::USB3_PSSEN), device.config32(intel::XUSB2PR));
            kprintln!(
                "  usb         : {chipset} {:04x}:{:04x} (subsystem {:04x}:{:04x}): EHCI->xHCI port routing: USB 3.0 SuperSpeed {ss_before:#06x} -> {ss_after:#06x} (allowed {usb3prm:#06x}), USB 2.0 {hs_before:#06x} -> {hs_after:#06x} (allowed {xusb2prm:#06x})",
                device.vendor,
                device.device,
                sub.0,
                sub.1
            );
            if usb3 == 0 && usb2 == 0 {
                kprintln!("  usb         : the firmware allows no port to move: the USB 2.0 ports stay on EHCI");
            } else if hs_after & usb2 != usb2 {
                kprintln!("  usb         : not every allowed USB 2.0 port moved ({hs_after:#06x} of {usb2:#06x})");
            }
            intel::moved(hs_before, hs_after) != 0 || intel::moved(ss_before, ss_after) != 0
        }
    }
}

/// The xHCI did not come up: the shared ports back to EHCI (Linux
/// `usb_disable_xhci_ports()`), or a stick in them would be seen by nobody.
///
/// # Safety
///
/// The configuration space of `device` is mapped.
unsafe fn release_intel_ports(device: &pci::Device, intel_ehci: bool) {
    use usb_hid::intel;
    if device.vendor != intel::VENDOR_INTEL || !intel_ehci {
        return;
    }
    let (ss, hs) = (device.config32(intel::USB3_PSSEN), device.config32(intel::XUSB2PR));
    if ss == u32::MAX || (ss == 0 && hs == 0) {
        return;
    }
    // SAFETY: see [`route_intel_ports`].
    unsafe {
        device.write_config32(intel::XUSB2PR, 0);
        device.write_config32(intel::USB3_PSSEN, 0);
    }
    kprintln!(
        "  usb         : the xHCI is down: ports given back to EHCI (USB 2.0 {hs:#06x} -> {:#06x}, SuperSpeed {ss:#06x} -> {:#06x})",
        device.config32(intel::XUSB2PR),
        device.config32(intel::USB3_PSSEN)
    );
}

/// Забрать контроллер у прошивки (USB Legacy Support, xHCI 1.1, 7.1).
///
/// Прошивка, у которой в настройках включена поддержка USB-клавиатуры, владеет
/// контроллером через обработчик SMM: он же изображает клавиатуру PS/2 для
/// загрузочного меню. Система обязана попросить контроллер себе и выключить
/// прерывания SMI — иначе обработчик прошивки продолжает работать с тем же
/// железом, что и драйвер. Linux делает это для каждого USB-контроллера ещё при
/// разборе PCI. У QEMU этой возможности нет, и там функция молчит.
///
/// Прошивка, не отпустившая контроллер за секунду, лишается его силой — тем же
/// способом, что в Linux: без контроллера система останется без ввода, а с
/// навязанным ей решением прошивка обычно справляется.
///
/// # Safety
///
/// Окно регистров должно быть отображено; вызывать до остановки и сброса.
unsafe fn take_from_firmware(regs: &Registers) {
    // SAFETY: контракт функции.
    let Some(at) = (unsafe { regs.find_ext_cap(EXT_CAP_LEGACY) }) else {
        return;
    };
    // SAFETY: `at` — найденная возможность USB Legacy Support; оба её регистра
    // по 32 бита.
    unsafe {
        let value = regs.read_cap32(at);
        if value & LEGSUP_BIOS_OWNED != 0 {
            regs.write_cap32(at, value | LEGSUP_OS_OWNED);
            let mut timeout = Timeout::new(HANDOFF_TIMEOUT_MS);
            loop {
                let now = regs.read_cap32(at);
                if now & LEGSUP_BIOS_OWNED == 0 {
                    kprintln!("  xhci        : the firmware handed the controller over");
                    break;
                }
                if timeout.expired() {
                    regs.write_cap32(at, (now & !LEGSUP_BIOS_OWNED) | LEGSUP_OS_OWNED);
                    kprintln!(
                        "  xhci        : the firmware kept the controller for {HANDOFF_TIMEOUT_MS} ms; taken anyway"
                    );
                    break;
                }
                core::hint::spin_loop();
            }
        } else {
            kprintln!("  xhci        : legacy support present, the firmware does not own the controller");
        }
        let control = regs.read_cap32(at + LEGCTLSTS_OFFSET);
        regs.write_cap32(at + LEGCTLSTS_OFFSET, (control & LEGCTLSTS_KEEP) | LEGCTLSTS_SMI_EVENTS);
    }
}

/// Обработчик прерывания контроллеров.
///
/// Делает три вещи и ни одной лишней: подтверждает прерывание у контроллера,
/// поднимает признак и будит задачу. Разбор колец остаётся задаче, потому что
/// он занимает сотни микросекунд, а всё это время прерывания были бы запрещены
/// — то есть ровно та болезнь, от которой прерывания и лечат.
///
/// Обработчик один на все контроллеры (фаза 68m): `fn()` не несёт, от кого
/// прерывание, поэтому подтверждаются все, у кого оно есть. У MSI и MSI-X
/// признак `IP` контроллер снимает сам, когда сообщение ушло, — там
/// подтверждается без проверки; общую линию `INTx` без признаков не трогаем.
///
/// Подтверждение идёт по адресам из [`ACK`], а не через лок контроллера (фаза
/// 68k): [`poll_hotplug`] держит контроллеры «в руках» сотни миллисекунд, и на
/// уровневой линии не снятый признак означал бы прерывание, повторяющееся без
/// конца всё это время. Оба бита сбрасываются записью единицы, и оба
/// обязательны: `EINT` в общем состоянии и `IP` у прерывателя — пока `IP`
/// стоит, следующего прерывания не будет, а линия не опустится.
pub fn on_interrupt() {
    let mut ours = false;
    for ack in &ACK {
        let status = ack.status.load(Ordering::Acquire);
        let iman = ack.iman.load(Ordering::Acquire);
        let delivery = Delivery::from_u8(ack.delivery.load(Ordering::Acquire));
        if status == 0 || iman == 0 || delivery == Delivery::Polled {
            continue;
        }
        // SAFETY: адреса положены `enable_interrupts` из отображённого окна
        // регистров, которое живёт всё время работы ядра.
        unsafe {
            let pending = core::ptr::read_volatile(status as *const u32)
                & regs::USBSTS_EVENT_INTERRUPT;
            let raised = core::ptr::read_volatile(iman as *const u32)
                & regs::IMAN_INTERRUPT_PENDING;
            if pending == 0 && raised == 0 && delivery == Delivery::Intx {
                continue;
            }
            core::ptr::write_volatile(status as *mut u32, regs::USBSTS_EVENT_INTERRUPT);
            core::ptr::write_volatile(
                iman as *mut u32,
                regs::IMAN_INTERRUPT_ENABLE | regs::IMAN_INTERRUPT_PENDING,
            );
        }
        ack.count.fetch_add(1, Ordering::Relaxed);
        ours = true;
    }
    if !ours {
        return;
    }
    EVENT_PENDING.store(true, Ordering::Release);
    crate::sched::wake_irq(IRQ_SOURCE);
    // USB disk transfers asleep in `storage_bulk` (hw-log15).
    crate::sched::hrsleep::signal(crate::sched::hrsleep::SRC_XHCI);
}

/// Разобрать накопившиеся события контроллеров.
///
/// Вызывается задачей — из обработчика прерывания её звать нельзя, см.
/// [`on_interrupt`].
pub fn service() {
    for controller in CONTROLLERS.lock().iter_mut() {
        controller.service();
    }
}

/// У каких контроллеров на портах что-то новое (или исчезло старое): по биту
/// на контроллер.
fn ports_changed(compare_mask: bool) -> u32 {
    let mut changed = 0;
    for (index, controller) in CONTROLLERS.lock().iter_mut().enumerate() {
        // Все контроллеры, без короткого замыкания: сверка обновляет маску.
        // SAFETY: контроллер существует, значит окно его регистров отображено.
        if unsafe { controller.ports_differ(compare_mask) } {
            changed |= 1 << index;
        }
    }
    changed
}

/// Перечислить порты заново у контроллеров из маски — то, что делает
/// «воткнули на ходу» работающим.
///
/// # Почему контроллеры забираются из глобала целиком
///
/// Потому что перечисление длится сотни миллисекунд, а [`crate::sync::SpinLock`]
/// держится с запрещёнными прерываниями: провести под ним сброс порта значило бы
/// остановить на это время часы и планировщик — то есть те самые часы, по
/// которым перечисление отсчитывает свои ожидания.
///
/// Пока контроллеры «в руках», опрос видит пустой список и ничего не делает.
/// Потерять этим нечего: события копятся в кольцах, а разберёт их первый же
/// вызов [`service`] после возврата.
fn poll_hotplug(mask: u32) {
    let mut taken = core::mem::take(&mut *CONTROLLERS.lock());
    let mut changed = false;
    for (index, controller) in taken.iter_mut().enumerate() {
        if mask & (1 << index) != 0 {
            // SAFETY: контроллер работает, вызов идёт из задачи.
            changed |= unsafe { controller.rescan() };
        }
    }
    if changed {
        if let Some(summary) = total(&taken) {
            kprintln!(
                "  usb         : now {} device(s), {} keyboard(s), {} pointer(s)",
                summary.devices,
                summary.keyboards,
                summary.mice
            );
        }
    }
    *CONTROLLERS.lock() = taken;
    super::storage::settle();
    super::net::settle();
}

/// Поднялся ли хоть один контроллер.
///
/// Нужно тому, кто решает, заводить ли задачу опроса: на машине без xHCI она
/// просыпалась бы десять раз в секунду ради вызова, которому нечего делать.
#[must_use]
pub fn is_present() -> bool {
    !DRIVEN.lock().is_empty()
}

/// Как часто опрашивать контроллер, когда прерывания недоступны.
///
/// Десять миллисекунд — это период опроса конечной точки прерываний у обеих
/// загрузочных устройств: чаще бессмысленно, реже — заметно пальцам.
const POLL_PERIOD_MS: u64 = 10;

/// Как часто сверять состав портов.
///
/// Полсекунды: человек, воткнувший мышь, не замечает такой задержки, а чтение
/// четырнадцати регистров дважды в секунду не стоит ничего. Чаще незачем — это
/// страховка на случай, когда событие от контроллера не пришло.
const PORT_CHECK_PERIOD_MS: u64 = 500;

/// Настроены ли прерывания у **всех** контроллеров. Решает, ждать задаче
/// события или часов: один контроллер на опросе — и опрашиваются все.
fn interrupts_enabled() -> bool {
    CONTROLLERS.lock().iter().all(|c| c.delivery() != Delivery::Polled)
}

/// Ссылка на устройство USB: контроллер и номер подъёма (фазы 68n, 68p).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct UsbHandle {
    controller: usize,
    serial: u32,
}

/// Ссылка на накопитель.
pub type StorageHandle = UsbHandle;

/// Чем кончилась bulk-передача накопителя.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BulkError {
    /// Устройство выдернуто.
    Gone,
    /// Передача не завершилась за отведённое время.
    Timeout,
    /// Точка ответила Stall; она уже сброшена.
    Stalled,
    /// Иной код завершения.
    Failed(u32),
    /// hw-log18: the disk did not answer its reset a moment ago - failed at
    /// once (see [`storage_reset`]).
    NotAnswering,
}

/// Какой буфер накопителя участвует в передаче.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum StorageBuffer {
    /// Блок команды (CBW), 31 байт.
    Command,
    /// Блок состояния (CSW), 13 байт.
    Status,
    /// Окно данных.
    Data,
}

/// Сколько ждать одной bulk-передачи: накопитель вправе думать над командой
/// секунды — раскрутка диска за мостом USB, запись во флеш.
const STORAGE_TIMEOUT_MS: u64 = 10_000;

/// Почему до устройства не дотянуться прямо сейчас.
enum Reach {
    /// Контроллеры «в руках» у перечисления портов — подождать.
    Busy,
    /// Устройства больше нет.
    Gone,
}

/// Исполнить `f` над контроллером и индексом устройства-накопителя.
fn with_storage<R>(handle: StorageHandle, f: impl FnOnce(&mut Controller, usize) -> R) -> Result<R, Reach> {
    let mut list = CONTROLLERS.lock();
    let Some(controller) = list.get_mut(handle.controller) else {
        return Err(Reach::Busy);
    };
    let Some(index) = controller
        .devices
        .iter()
        .position(|d| d.serial == handle.serial && d.storage.is_some())
    else {
        return Err(Reach::Gone);
    };
    Ok(f(controller, index))
}

/// То же, что [`with_storage`], но пока контроллеры «в руках» у перечисления
/// портов — ждать (до [`STORAGE_TIMEOUT_MS`]), а не сдаваться.
///
/// 16.11, ПК Романа: соседние устройства, которые не поднимаются, гоняют
/// перечисление каждые несколько секунд, и чтение с флешки в этот момент
/// получало «устройство пропало» — установка OBSOS с живой флешки обрывалась.
fn with_storage_patient<R>(handle: StorageHandle, f: impl FnOnce(&mut Controller, usize) -> R) -> Result<R, Reach> {
    let mut timeout = Timeout::new(STORAGE_TIMEOUT_MS);
    loop {
        {
            let mut list = CONTROLLERS.lock();
            if let Some(controller) = list.get_mut(handle.controller) {
                let index = controller
                    .devices
                    .iter()
                    .position(|d| d.serial == handle.serial && d.storage.is_some())
                    .ok_or(Reach::Gone)?;
                return Ok(f(controller, index));
            }
        }
        if timeout.expired() {
            return Err(Reach::Busy);
        }
        core::hint::spin_loop();
    }
}

/// Размер окна данных накопителя.
#[must_use]
pub fn storage_window(handle: StorageHandle) -> Option<usize> {
    with_storage_patient(handle, |c, i| c.devices[i].storage.as_ref().map_or(0, |s| s.window.1)).ok()
}

/// Доступ к блоку команды (CBW), блоку состояния (CSW) и окну данных — под
/// локом контроллера, на время `f`.
pub fn with_storage_buffers<R>(
    handle: StorageHandle,
    f: impl FnOnce(&mut [u8], &mut [u8], &mut [u8]) -> R,
) -> Option<R> {
    with_storage_patient(handle, |c, i| {
        let device = &c.devices[i];
        let storage = device.storage.as_ref()?;
        // SAFETY: страница устройства и буфер данных выделены и живут, пока
        // устройство в списке, а список заперт; срезы не пересекаются.
        let (command, status, data) = unsafe {
            let page = device.report.as_ptr::<u8>();
            (
                core::slice::from_raw_parts_mut(page.add(STORAGE_CBW_OFFSET), 31),
                core::slice::from_raw_parts_mut(page.add(STORAGE_CSW_OFFSET), 13),
                core::slice::from_raw_parts_mut(storage.data_ptr().add(storage.window.0), storage.window.1),
            )
        };
        Some(f(command, status, data))
    })
    .ok()
    .flatten()
}

/// Bulk-передача накопителя: `len` байт буфера `buffer`, к устройству или от
/// него. Возвращает, сколько байт прошло.
///
/// Дескриптор ставится под локом контроллера, а завершение ждётся без него:
/// событие разбирает тот, кто первым возьмёт кольцо, — эта же функция или
/// задача USB, — а [`Controller::handle_transfer_event`] запоминает его у
/// устройства.
pub fn storage_bulk(handle: StorageHandle, dir_in: bool, buffer: StorageBuffer, len: usize) -> Result<usize, BulkError> {
    let mut timeout = Timeout::new(STORAGE_TIMEOUT_MS);
    let started = crate::time::uptime_ns();
    // Поставить дескриптор.
    let by_irq;
    loop {
        let queued = with_storage(handle, |c, i| {
            let by_irq = c.delivery() != Delivery::Polled;
            let device = &mut c.devices[i];
            let slot = device.slot;
            let page = device.report.phys().as_u64();
            let Some(storage) = device.storage.as_mut() else {
                return Some(by_irq);
            };
            if storage.sick_until > crate::time::uptime_ns() {
                return None;
            }
            let phys = match buffer {
                StorageBuffer::Command => page + STORAGE_CBW_OFFSET as u64,
                StorageBuffer::Status => page + STORAGE_CSW_OFFSET as u64,
                StorageBuffer::Data => storage.data_phys() + storage.window.0 as u64,
            };
            let len = match buffer {
                StorageBuffer::Data => len.min(storage.window.1),
                _ => len,
            };
            let packet = u64::from(if dir_in { storage.found.in_packet } else { storage.found.out_packet }.max(1));
            let (ring, target) = if dir_in {
                (&mut storage.bulk_in, storage.in_target)
            } else {
                (&mut storage.bulk_out, storage.out_target)
            };
            storage.done = None;
            storage.td_closed = false;
            // One transfer descriptor, a TRB per 64 KiB-bounded piece (hw-log15:
            // a 128 KiB window instead of 32 KiB - a quarter of the commands).
            let (mut at, end) = (phys, phys + len as u64);
            let mut count = 0;
            loop {
                let piece_end = end.min((at | 0xFFFF) + 1);
                let piece = piece_end - at;
                let last = piece_end >= end || count + 1 == STORAGE_TD_MAX;
                let piece = if last { end - at } else { piece };
                // TD Size: packets left after this TRB (xHCI 4.11.2.4).
                let td_size = if last { 0 } else { (end - piece_end).div_ceil(packet).min(31) as u32 };
                let addr = ring.push(Trb {
                    parameter: at,
                    status: piece as u32 | (td_size << 17),
                    // Короткий пакет от устройства — событие (ISP), а не тишина.
                    control: (ring::TRB_NORMAL << ring::TRB_TYPE_SHIFT)
                        | if last { ring::TRB_IOC } else { ring::TRB_CHAIN }
                        | if dir_in { ring::TRB_ISP } else { 0 },
                });
                storage.td[count] = (addr, piece as u32);
                count += 1;
                if last {
                    break;
                }
                at = piece_end;
            }
            storage.td_count = count;
            storage.awaited = storage.td[count - 1].0;
            // SAFETY: дескриптор записан целиком до звонка.
            unsafe { c.regs.ring_doorbell(slot, target) };
            Some(by_irq)
        });
        match queued {
            Ok(Some(irq)) => {
                by_irq = irq;
                break;
            }
            Ok(None) => return Err(BulkError::NotAnswering),
            Err(Reach::Gone) => return Err(BulkError::Gone),
            Err(Reach::Busy) => {}
        }
        if timeout.expired() {
            return Err(BulkError::Timeout);
        }
        core::hint::spin_loop();
    }
    // Дождаться завершения. Первые витки — опросом (короткие команды
    // кончаются за микросекунды), дальше между опросами процессор отдаётся
    // другим задачам (21.11): ожидание записи на флешку журнала или чтения
    // большого куска не держит процессор и не долбит общий замок
    // контроллеров, нужный диску игры и задаче USB.
    //
    // hw-log15: `yield_now` next to D2R's ready threads gave the CPU away
    // for a whole slice - 2.2-2.8 ms per `pread` on the game disk. Now
    // (`usbwait irq`, default) after a short poll the waiter sleeps until
    // the controller's interrupt (hrsleep event `SRC_XHCI`) or 0.5 ms.
    let mut polls = 0u32;
    let fine = by_irq
        && STORAGE_IRQ_WAIT.load(Ordering::Relaxed)
        && crate::arch::interrupts::enabled()
        && crate::sched::preemption_on()
        && crate::sched::hrsleep::enabled();
    let finish = |result: Result<usize, BulkError>| {
        let took = crate::time::uptime_ns().saturating_sub(started);
        STORAGE_BULKS.fetch_add(1, Ordering::Relaxed);
        STORAGE_BULK_NS.fetch_add(took, Ordering::Relaxed);
        if matches!(buffer, StorageBuffer::Data) {
            STORAGE_DATA_BULKS.fetch_add(1, Ordering::Relaxed);
            STORAGE_DATA_NS.fetch_add(took, Ordering::Relaxed);
        }
        if let Ok(bytes) = result {
            STORAGE_BULK_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
        }
        result
    };
    loop {
        polls = polls.saturating_add(1);
        let seen = crate::sched::hrsleep::generation(crate::sched::hrsleep::SRC_XHCI);
        if !fine && polls > 64 && crate::arch::interrupts::enabled() && crate::sched::preemption_on() {
            crate::sched::yield_now();
        }
        let done = with_storage(handle, |c, i| {
            // SAFETY: окно регистров отображено, кольцо событий сообщено.
            unsafe { c.drain_events(None) };
            c.devices[i].storage.as_mut().and_then(|s| s.done.take())
        });
        match done {
            Ok(Some((code, residual))) => {
                if code == ring::COMPLETION_SUCCESS || code == ring::COMPLETION_SHORT_PACKET {
                    return finish(Ok(len - (residual as usize).min(len)));
                }
                if code == COMPLETION_STALL {
                    // SAFETY: устройство — накопитель в списке.
                    let _ = with_storage(handle, |c, i| unsafe { c.recover_endpoint(i, dir_in) });
                    return finish(Err(BulkError::Stalled));
                }
                return finish(Err(BulkError::Failed(code)));
            }
            Ok(None) | Err(Reach::Busy) => {}
            Err(Reach::Gone) => return Err(BulkError::Gone),
        }
        if timeout.expired() {
            return Err(BulkError::Timeout);
        }
        let now = crate::time::uptime_ns();
        if fine && now.saturating_sub(started) > STORAGE_SPIN_NS {
            STORAGE_SLEEPS.fetch_add(1, Ordering::Relaxed);
            crate::sched::hrsleep::sleep_until_ns(
                now + STORAGE_SLEEP_NS,
                crate::sched::hrsleep::SRC_XHCI,
                seen,
                || false,
            );
            continue;
        }
        core::hint::spin_loop();
    }
}

/// `usbwait irq|poll` (hw-log15): a USB disk transfer waits for the
/// controller's interrupt after a short poll (`irq`), or polls and yields as
/// before 22.11 (`poll`).
pub static STORAGE_IRQ_WAIT: AtomicBool = AtomicBool::new(true);
/// Poll this long before sleeping (short commands end in microseconds).
const STORAGE_SPIN_NS: u64 = 20_000;
/// Backstop of one sleep if the interrupt is lost.
const STORAGE_SLEEP_NS: u64 = 500_000;
/// USB disk bulk transfers: count, ns from queueing to completion, bytes,
/// sleeps waiting for the interrupt (perf-diag).
static STORAGE_BULKS: AtomicU64 = AtomicU64::new(0);
static STORAGE_BULK_NS: AtomicU64 = AtomicU64::new(0);
static STORAGE_BULK_BYTES: AtomicU64 = AtomicU64::new(0);
static STORAGE_SLEEPS: AtomicU64 = AtomicU64::new(0);
/// hw-log17: the data stages alone (the bulk count above includes the
/// 31-byte CBW and 13-byte CSW of every command, so "KiB each" was a third
/// of the real command size).
static STORAGE_DATA_BULKS: AtomicU64 = AtomicU64::new(0);
static STORAGE_DATA_NS: AtomicU64 = AtomicU64::new(0);

/// `(data stages, their ns)` of USB disk commands since boot.
#[must_use]
pub fn storage_data_stats() -> (u64, u64) {
    (STORAGE_DATA_BULKS.load(Ordering::Relaxed), STORAGE_DATA_NS.load(Ordering::Relaxed))
}

/// `(bulk transfers, their ns, bytes, sleeps)` of USB disks since boot.
#[must_use]
pub fn storage_stats() -> (u64, u64, u64, u64) {
    (
        STORAGE_BULKS.load(Ordering::Relaxed),
        STORAGE_BULK_NS.load(Ordering::Relaxed),
        STORAGE_BULK_BYTES.load(Ordering::Relaxed),
        STORAGE_SLEEPS.load(Ordering::Relaxed),
    )
}

/// Сброс Bulk-Only (класс 8, запрос `0xFF`) и снятие остановки с обеих точек —
/// то, что спецификация велит после ошибки фазы.
///
/// hw-log18 (Netac USB disk: every read `Failed(4)`, control requests not
/// answered): the reset, both endpoints and their `CLEAR_FEATURE`s ran under
/// one hold of the controllers' spin lock - three 500 ms timeouts, 1.5 s with
/// interrupts off per failing read (keyboard and mouse froze, a file dialog on
/// that disk took minutes). Now each step takes the lock on its own, the
/// endpoints are reset only by their state, and when the Bulk-Only reset
/// itself is not answered the device gets no `CLEAR_FEATURE`s and is "not
/// answering" for [`STORAGE_SICK_NS`]: transfers fail at once (EIO in
/// microseconds instead of 1.5 s x the file system's retries).
pub fn storage_reset(handle: StorageHandle) {
    let now = crate::time::uptime_ns();
    let started = now;
    let ready = with_storage(handle, |c, i| c.devices[i].storage.as_ref().map(|s| (c.devices[i].slot, s.found.interface, s.sick_until)));
    let Ok(Some((slot, interface, sick_until))) = ready else {
        return;
    };
    if sick_until > now {
        return;
    }
    // SAFETY: устройство — накопитель в списке (замок взят заново).
    let answered = with_storage(handle, |c, _| unsafe { c.slot_control(slot, [0x21, 0xFF, 0, 0, interface, 0, 0, 0], 0, false) });
    let answered = match answered {
        Ok(Ok(_)) => true,
        Ok(Err(err)) => {
            kprintln!("  usb-storage : Bulk-Only reset failed: {err}");
            false
        }
        Err(_) => return,
    };
    for dir_in in [true, false] {
        // SAFETY: устройство — накопитель в списке.
        let _ = with_storage(handle, |c, i| unsafe { c.recover_endpoint_with(i, dir_in, answered) });
    }
    if !answered {
        let _ = with_storage(handle, |c, i| {
            if let Some(storage) = c.devices[i].storage.as_mut() {
                storage.sick_until = crate::time::uptime_ns() + STORAGE_SICK_NS;
            }
        });
        STORAGE_SICK.fetch_add(1, Ordering::Relaxed);
    }
    let took = crate::time::uptime_ns().saturating_sub(started) / 1_000_000;
    kprintln!("  usb-storage : reset in {took} ms{}", if answered { "" } else { ", the disk does not answer: transfers fail at once for 3 s" });
}

/// How long a disk whose Bulk-Only reset went unanswered fails at once.
const STORAGE_SICK_NS: u64 = 3_000_000_000;
/// Times a disk was marked "not answering" since boot.
static STORAGE_SICK: AtomicU64 = AtomicU64::new(0);

/// Код завершения Stall Error.
const COMPLETION_STALL: u32 = 6;

/// Чем кончилась попытка передать кадр по USB-сети.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetError {
    /// Все ячейки передачи в полёте.
    Busy,
    /// Устройство выдернуто.
    Gone,
    /// Кадр длиннее ячейки.
    TooLong,
}

/// Исполнить `f` над контроллером и индексом сетевой функции. `None` —
/// контроллеры заняты перечислением; `Err` — устройства нет.
fn with_net<R>(handle: UsbHandle, f: impl FnOnce(&mut Controller, usize) -> R) -> Result<Option<R>, NetError> {
    let mut list = CONTROLLERS.lock();
    let Some(controller) = list.get_mut(handle.controller) else {
        return Ok(None);
    };
    let Some(index) = controller.devices.iter().position(|d| d.serial == handle.serial && d.net.is_some())
    else {
        return Err(NetError::Gone);
    };
    Ok(Some(f(controller, index)))
}

/// Управляющая передача сетевой функции во время работы: `out` — данные к
/// устройству, `in_len` — сколько ждать от него. Возвращает принятое.
pub fn net_control(handle: UsbHandle, setup: [u8; 8], out: &[u8], in_len: u16) -> Result<Vec<u8>, NetError> {
    let mut timeout = Timeout::new(STORAGE_TIMEOUT_MS);
    loop {
        let done = with_net(handle, |c, i| {
            let device = &c.devices[i];
            let slot = device.slot;
            // SAFETY: страница устройства выделена и живёт, пока оно в списке.
            let page = unsafe { device.report.as_ptr::<u8>() };
            let length = if out.is_empty() { in_len } else { out.len().min(PAGE_SIZE) as u16 };
            // SAFETY: страница устройства выделена и не занята — у сетевой
            // функции она служит только управляющим передачам.
            unsafe { core::ptr::copy_nonoverlapping(out.as_ptr(), page, out.len().min(PAGE_SIZE)) };
            // SAFETY: устройство сконфигурировано и стоит в списке.
            let read = unsafe { c.slot_control(slot, setup, length, out.is_empty() && in_len > 0) };
            read.map(|read| {
                let read = if out.is_empty() { read } else { 0 };
                // SAFETY: страница выделена, прочитано `read` байт.
                unsafe { core::slice::from_raw_parts(page, read) }.to_vec()
            })
        })?;
        match done {
            Some(Ok(bytes)) => return Ok(bytes),
            Some(Err(_)) => return Err(NetError::Gone),
            None => {}
        }
        if timeout.expired() {
            return Err(NetError::Gone);
        }
        core::hint::spin_loop();
    }
}

/// Начать приём: поставить все приёмные ячейки.
pub fn net_start(handle: UsbHandle) {
    // SAFETY: устройство — сетевая функция в списке.
    let _ = with_net(handle, |c, i| unsafe { c.queue_rx(i) });
}

/// Забрать принятый кусок (ответ одной bulk-передачи) в `out`. `Ok(None)` —
/// пока ничего.
pub fn net_receive(handle: UsbHandle, out: &mut [u8]) -> Result<Option<usize>, NetError> {
    let got = with_net(handle, |c, i| {
        // SAFETY: окно регистров отображено, кольцо событий сообщено.
        unsafe { c.drain_events(None) };
        let net = c.devices[i].net.as_mut()?;
        let (cell, len) = net.rx_done.pop_front()?;
        let len = len.min(out.len());
        // SAFETY: ячейка внутри буфера приёма, передача завершена.
        let data = unsafe { core::slice::from_raw_parts(net.rx.as_ptr::<u8>().add(cell * NET_SLOT), len) };
        out[..len].copy_from_slice(data);
        // SAFETY: см. выше.
        unsafe { c.queue_rx(i) };
        Some(len)
    })?;
    Ok(got.flatten())
}

/// Отправить кусок (одну bulk-передачу). `zlp` — дописать пакет нулевой
/// длины, если кусок кратен размеру пакета: так ECM узнаёт конец кадра.
pub fn net_send(handle: UsbHandle, data: &[u8], zlp: bool) -> Result<(), NetError> {
    if data.len() > NET_SLOT {
        return Err(NetError::TooLong);
    }
    let sent = with_net(handle, |c, i| {
        // SAFETY: см. `net_receive`.
        unsafe { c.drain_events(None) };
        let device = &mut c.devices[i];
        let slot = device.slot;
        let net = device.net.as_mut()?;
        let cell = net.tx_trb.iter().position(|addr| *addr == 0)?;
        let phys = net.tx.phys().as_u64() + (cell * NET_SLOT) as u64;
        // SAFETY: ячейка внутри буфера передачи и свободна.
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), net.tx.as_ptr::<u8>().add(cell * NET_SLOT), data.len());
        }
        net.tx_trb[cell] = net.bulk_out.push(Trb {
            parameter: phys,
            status: data.len() as u32,
            control: (ring::TRB_NORMAL << ring::TRB_TYPE_SHIFT) | ring::TRB_IOC,
        });
        if zlp && !data.is_empty() && data.len() % usize::from(net.found.out_packet.max(1)) == 0 {
            net.bulk_out.push(Trb { parameter: phys, status: 0, control: ring::TRB_NORMAL << ring::TRB_TYPE_SHIFT });
        }
        let target = net.out_target;
        // SAFETY: дескрипторы записаны целиком до звонка.
        unsafe { c.regs.ring_doorbell(slot, target) };
        Some(())
    })?;
    match sent {
        Some(Some(())) => Ok(()),
        _ => Err(NetError::Busy),
    }
}

/// Тело задачи, обслуживающей контроллер.
///
/// До Phase 13d опрос жил в задаче оболочки, и это работало ровно потому, что
/// оболочка крутилась без остановки. Как только она научилась спать в ожидании
/// ввода, оказалось, что ждать ей нечего: события ввода рождал этот самый опрос,
/// и оболочка, уснувшая до него, не проснулась бы никогда. Круг разорвало то,
/// что опрос стал отдельной задачей со своими часами.
///
/// Теперь у той же задачи часов нет. Она спит, пока контроллер не подаст
/// прерывание, и просыпается ровно на события — а не сто раз в секунду ради
/// того, чтобы убедиться, что никто не нажал ни одной клавиши. Разница видна не
/// в клавиатуре (задержка была и осталась незаметной), а в том, что машине,
/// которой нечего делать, больше ничто не мешает стоять.
///
/// На машине без MSI-X задача возвращается к прежнему поведению. Это не
/// запасной путь на всякий случай: контроллер, чья таблица векторов лежит в
/// незанятом BAR, существует, и клавиатура на нём должна работать.
/// Наибольший сон задачи обслуживания при работающих прерываниях, мс.
const IRQ_SAFETY_MS: u64 = 250;
/// Наименьший промежуток между пересборками портов, мс.
const HOTPLUG_MIN_MS: u64 = 200;

pub fn service_task() {
    let by_interrupt = interrupts_enabled();
    let mut next_port_check = 0u64;
    let mut next_hotplug = 0u64;
    let mut pending_hotplug = 0u32;

    loop {
        service();

        // Порты сверяются по часам, а не только по событию, и период у сверки
        // свой — она стоит чтения регистра на порт, тогда как разбор кольца
        // происходит на каждое прерывание.
        //
        // Зачем вообще сверять, если контроллер обязан прислать событие: затем,
        // что «обязан» — это про исправную машину. На той, где мышь работает, а
        // клавиатура появляется на шине через несколько секунд после загрузки,
        // событие до драйвера так и не дошло, и устройство не существовало для
        // системы до перезагрузки.
        let now = time::uptime_ms();
        let compare_mask = now >= next_port_check;
        if compare_mask {
            next_port_check = now.saturating_add(PORT_CHECK_PERIOD_MS);
        }
        let changed = ports_changed(compare_mask);
        // Пересборка не чаще раза в 200 мс: между ними задача разбирает
        // кольца событий, то есть ввод (15.11, см. `failed_ports`).
        pending_hotplug |= changed;
        if pending_hotplug != 0 && now >= next_hotplug {
            next_hotplug = now.saturating_add(HOTPLUG_MIN_MS);
            poll_hotplug(core::mem::take(&mut pending_hotplug));
        }

        if by_interrupt {
            // Признак проверяется **под локом планировщика** — в этом весь
            // смысл `block_on_irq`. Прерывание, пришедшее между «проверил» и
            // «уснул», иначе не разбудило бы никого: будить было бы ещё некого.
            //
            // Здесь сон без срока, и это осознанно: машина с работающими
            // прерываниями присылает событие об изменении состояния порта, и
            // именно оно разбудит задачу. Сверка по часам остаётся страховкой
            // для машин на опросе — а это ровно те машины, где событие и не
            // доходило.
            //
            // Срок всё же есть (15.11, настольный ПК на AMD B840: мышь рывками,
            // клавиатура теряла символы): если сообщение MSI где-то теряется,
            // без срока ввод ждал бы следующего прерывания. Четверть секунды —
            // страховка, а не опрос: лишних пробуждений четыре в секунду.
            crate::sched::block_on_irq_until(IRQ_SOURCE, IRQ_SAFETY_MS, || {
                EVENT_PENDING.swap(false, Ordering::AcqRel)
            });
        } else {
            crate::sched::sleep_ms(POLL_PERIOD_MS);
        }
    }
}

/// Сводка для диагностики — по всем контроллерам.
#[must_use]
pub fn summary() -> Option<Summary> {
    total(&CONTROLLERS.lock())
}
