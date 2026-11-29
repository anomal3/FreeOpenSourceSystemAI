//! AHCI: диск, подключённый по SATA.
//!
//! Зачем он нужен, если есть virtio-blk. Затем, что virtio-blk есть только там,
//! где кто-то согласился его предоставить: в QEMU он есть, в VirtualBox с
//! настройками по умолчанию — нет, а в ноутбуке нет и подавно. Пока в ядре был
//! один дисковый драйвер, установка в чужой гипервизор была дорогой в один
//! конец: установщик пишет диск через Block I/O прошивки и справляется, а
//! установленная система своего корня не находит. AHCI — первый из двух
//! драйверов, которые это закрывают (второй, NVMe, — фаза 26b).
//!
//! # Что такое AHCI в трёх абзацах
//!
//! Контроллер — обычное устройство PCI класса 0x01/0x06/0x01, у которого пятый
//! BAR указывает на окно регистров (ABAR). В окне сначала общие регистры
//! контроллера, а с адреса 0x100 — по 128 байт на каждый из портов; порт — это
//! разъём, в который воткнут (или не воткнут) диск. Какие порты вообще
//! существуют, сказано в маске `PI`; есть ли за портом диск — в `PxSSTS`.
//!
//! Команда передаётся не через регистры, а через память. У порта есть список
//! команд (32 заголовка по 32 байта) и область приёма ответов; заголовок
//! указывает на таблицу команды, в которой лежит FIS — двадцать байт, где
//! записаны код команды ATA, номер сектора и число секторов, — и таблица
//! PRDT, описывающая, куда положить данные. Запуск команды — установка бита её
//! слота в `PxCI`; завершение — сброс этого бита самим контроллером.
//!
//! Отсюда три требования, которые нельзя нарушить: все эти структуры должны
//! быть видны устройству (то есть жить в DMA-окне, а не в куче), выровнены
//! (список команд — на 1 КиБ, область приёма — на 256 байт, таблица — на 128),
//! и записаны до того, как будет взведён бит в `PxCI`. Выравнивание даётся
//! даром: [`crate::mm::dma::alloc`] отдаёт буферы, выровненные на страницу.
//!
//! # Как ожидается завершение
//!
//! Прерыванием, если контроллер согласился его прислать (фаза 52), и холостым
//! циклом, если нет. Прерывание тут не ради скорости — команда от этого не
//! выполняется быстрее, — а ради того, чем занят процессор, пока диск отвечает:
//! на настоящем SATA ответ идёт миллисекунды, и всё это время крутить `PxCI` в
//! цикле означает держать ядро занятым ничем.
//!
//! Холостой цикл остаётся не как пережиток, а как обязательный путь: корень
//! монтируется **до** запуска планировщика, и спать там некому и не на чем. По
//! той же причине сон ограничен коротким сроком и повторяется: потерянное
//! прерывание стоит один срок, а не остановившееся ядро.
//!
//! Ограничение по времени на команду при этом настоящее на обоих путях, по
//! монотонному счётчику из фазы 17: отказавший диск обязан привести к
//! сообщению, а не к молча остановившемуся ядру.
//!
//! Одновременных команд тоже нет: используется слот 0 и только он. Очередь на
//! 32 команды имеет смысл там, где есть кому их выдавать; сегодня выше по стеку
//! стоит одно чтение за другим.

use alloc::boxed::Box;
use alloc::sync::Arc;
use core::sync::atomic::{AtomicU32, Ordering};
use alloc::vec::Vec;

use crate::mm::dma::{self, DmaBuffer, DmaError};
use crate::mm::{PageFlags, PhysAddr, VirtAddr};
use crate::pci::{self, Device};
use crate::{kprintln, time};

/// Класс устройства PCI: контроллер запоминающих устройств.
const CLASS_STORAGE: u8 = 0x01;
/// Подкласс: SATA.
const SUBCLASS_SATA: u8 = 0x06;
/// Интерфейс: AHCI 1.0. Тот же контроллер, переключённый в режим совместимости
/// с IDE, объявляет другой `prog_if` — и это другой драйвер, которого здесь нет.
const PROG_IF_AHCI: u8 = 0x01;

// --- общие регистры контроллера ---------------------------------------------

/// Возможности контроллера.
const HBA_CAP: usize = 0x00;
/// Общее управление.
const HBA_GHC: usize = 0x04;
/// Какие порты просят внимания. Бит на порт; снимается записью единицы.
const HBA_IS: usize = 0x08;
/// Маска существующих портов.
const HBA_PI: usize = 0x0C;
/// Версия.
const HBA_VS: usize = 0x10;

/// `GHC.AE` — включить режим AHCI. Без него контроллер притворяется IDE.
const GHC_AE: u32 = 1 << 31;
/// `GHC.IE` — контроллеру разрешено прерывать процессор. Общий выключатель над
/// всеми `PxIE`: при сброшенном бите порт может сколько угодно взводить `PxIS`,
/// наружу это не выйдет.
const GHC_IE: u32 = 1 << 1;

/// `CAP.S64A` — контроллер умеет 64-битные адреса.
const CAP_S64A: u32 = 1 << 31;
/// `CAP.NP` — число портов минус один, младшие пять бит.
const CAP_NP_MASK: u32 = 0x1F;
/// `CAP.SNCQ`: контроллер умеет очередь команд устройства (NCQ).
const CAP_SNCQ: u32 = 1 << 30;

/// Начало области портов и шаг между ними.
const PORT_BASE: usize = 0x100;
const PORT_STRIDE: usize = 0x80;

/// Сколько портов может быть у контроллера по спецификации.
const MAX_PORTS: usize = 32;

// --- регистры порта ----------------------------------------------------------

const PX_CLB: usize = 0x00;
const PX_CLBU: usize = 0x04;
const PX_FB: usize = 0x08;
const PX_FBU: usize = 0x0C;
const PX_IS: usize = 0x10;
const PX_IE: usize = 0x14;
const PX_CMD: usize = 0x18;
const PX_TFD: usize = 0x20;
const PX_SIG: usize = 0x24;
const PX_SSTS: usize = 0x28;
const PX_SCTL: usize = 0x2C;
const PX_SERR: usize = 0x30;
const PX_CI: usize = 0x38;
/// `PxSACT`: теги команд NCQ, которые устройство ещё не завершило.
const PX_SACT: usize = 0x34;

/// `PxCMD.ST` — обрабатывать команды.
const CMD_ST: u32 = 1 << 0;
/// `PxCMD.FRE` — принимать ответы устройства.
const CMD_FRE: u32 = 1 << 4;
/// `PxCMD.FR` — приём ответов действительно идёт.
const CMD_FR: u32 = 1 << 14;
/// `PxCMD.CR` — обработка команд действительно идёт.
const CMD_CR: u32 = 1 << 15;

/// `PxTFD.STS.BSY` — устройство занято.
const TFD_BSY: u32 = 1 << 7;
/// `PxTFD.STS.DRQ` — устройство ждёт передачи данных.
const TFD_DRQ: u32 = 1 << 3;
/// `PxTFD.STS.ERR` — последняя команда закончилась ошибкой.
const TFD_ERR: u32 = 1 << 0;

/// `PxIS.TFES` — ошибка в регистре состояния задачи.
const IS_TFES: u32 = 1 << 30;

/// Какие события порта нам интересны: пришёл кадр регистров от устройства
/// (`DHRS`) — обычное завершение команды DMA, кадр PIO (`PSS`), кадр данных
/// (`DSS`), кадр очереди (`SDBS`) и ошибка (`TFES`).
///
/// Ошибка включена не для полноты: при отказе устройство вправе не снять бит
/// слота, и без её прерывания ждущий проснулся бы только по сроку — то есть
/// через десять секунд вместо сразу.
const PORT_INTERRUPTS: u32 = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | IS_TFES;

/// `PxSSTS.DET` — что физически происходит на линии. Три означает «устройство
/// есть, связь установлена»; единица — «что-то есть, но связи нет», и это не то
/// же самое, что пустой разъём.
const SSTS_DET_MASK: u32 = 0x0F;
const SSTS_DET_PRESENT: u32 = 0x03;
/// `PxSSTS.IPM` — состояние управления питанием. Единица означает «активно».
const SSTS_IPM_SHIFT: u32 = 8;
const SSTS_IPM_MASK: u32 = 0x0F;
const SSTS_IPM_ACTIVE: u32 = 0x01;

/// Подпись обычного диска ATA в `PxSIG`. У ATAPI (привод CD) она другая, и
/// драйвера для него здесь нет: команды у него свои, через пакет SCSI.
const SIG_ATA: u32 = 0x0000_0101;

/// `PxSCTL.DET` — чем управляем физической линией. Единица означает «держать
/// сброс», ноль — «работать».
const SCTL_DET_MASK: u32 = 0x0F;
const SCTL_DET_RESET: u32 = 0x01;

// --- команды ATA -------------------------------------------------------------

/// Опознание устройства: 512 байт о том, что это за диск.
const ATA_IDENTIFY: u8 = 0xEC;
/// Чтение с 48-битным адресом.
const ATA_READ_DMA_EXT: u8 = 0x25;
/// Запись с 48-битным адресом.
const ATA_WRITE_DMA_EXT: u8 = 0x35;
/// Сбросить кеш записи на носитель.
const ATA_FLUSH_CACHE_EXT: u8 = 0xEA;
/// `READ FPDMA QUEUED` и `WRITE FPDMA QUEUED` — чтение и запись очередью NCQ.
const ATA_READ_FPDMA: u8 = 0x60;
const ATA_WRITE_FPDMA: u8 = 0x61;

/// Тип FIS «регистры, от хоста к устройству».
const FIS_TYPE_H2D: u8 = 0x27;
/// Бит в байте 1 FIS: это команда, а не обновление регистров.
const FIS_H2D_COMMAND: u8 = 1 << 7;

/// Сколько байт возвращает команда IDENTIFY — всегда 512, независимо от того,
/// какие сектора у диска: это размер ответа, а не носителя.
const IDENTIFY_BYTES: usize = 512;

/// Размер сектора по умолчанию, пока диск не сказал иного. Диски с 4096 существуют, и молча
/// считать их 512-байтными — способ потерять данные; такой диск отвергается с
/// сообщением.
pub const SECTOR_SIZE: usize = 512;

/// Наибольшая передача за одну команду; буфер выделяется один раз на всё время
/// работы.
///
/// Было 64 КиБ, как у virtio-blk. Запросы сверху крупнее: упреждающее чтение
/// страниц — окнами до мегабайта, ext2 режет их по 256 КиБ и склеивает
/// смежные блоки в одно чтение. На 64 КиБ каждый такой кусок становился
/// четырьмя полными кругами «команда — ожидание — копирование», и диск стоял,
/// пока шло копирование (31.10.2026: запуск Rider упирается в диск). Один
/// элемент PRDT берёт до 4 МиБ.
const MAX_TRANSFER: usize = 256 * 1024;

/// Сколько ждать, пока порт остановится или запустится.
const PORT_TIMEOUT_MS: u64 = 1_000;
/// Сколько ждать выполнения команды. Секунды, а не миллисекунды: под TCG
/// эмулируемый диск бывает медленным, а ложный отказ здесь означает систему без
/// корня.
const COMMAND_TIMEOUT_MS: u64 = 10_000;

/// На сколько засыпать за раз, ожидая завершения. Как у virtio-blk, и по той же
/// причине: это срок **неполучения** прерывания, а не срок ответа диска.
const SLEEP_SLICE_MS: u64 = 1;

/// Ярлык, по которому планировщик будит ждущих ответа от AHCI.
///
/// Он один на весь контроллер, а не на порт, потому что прерывание одно на весь
/// контроллер. Разбудить лишнего ждущего не вредно: проснувшись, каждый
/// проверяет **свой** `PxCI`, и чужое завершение он просто не увидит.
const IRQ_SOURCE: u32 = crate::irq::source::AHCI;

/// Окно регистров контроллера — для обработчика прерывания.
///
/// Обработчик вызывается без аргументов, а снять признак прерывания нужно
/// именно в регистрах: адрес приходится оставлять здесь. Ноль означает «MSI не
/// настроен», и это же начальное значение. Контроллер поддерживается один — тот
/// же, что и в `probe`.
static CONTROLLER: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Прерывание от контроллера AHCI.
///
/// Признак снимается здесь и в правильном порядке — сначала у порта, потом у
/// контроллера. Обратный порядок оставил бы бит порта взведённым, и следующий
/// же взгляд контроллера снова поднял бы прерывание: MSI от этого не зациклится
/// (он не уровневый), но `HBA_IS` больше никогда не стал бы нулём.
pub fn on_interrupt() {
    let base = CONTROLLER.load(core::sync::atomic::Ordering::Relaxed);
    if base != 0 {
        let base = VirtAddr::new(base);
        // SAFETY: адрес положен сюда только после отображения окна, и окно
        // живёт всё время работы ядра.
        unsafe {
            let pending = read32(base, HBA_IS);
            for index in 0..MAX_PORTS {
                if pending & (1 << index) == 0 {
                    continue;
                }
                let port = VirtAddr::new(base.as_usize() + PORT_BASE + index * PORT_STRIDE);
                // Читается и записывается обратно то же значение: единица
                // снимает бит, ноль его не трогает. Записывать `u32::MAX` здесь
                // нельзя — так снялись бы и признаки, взведённые между чтением
                // и записью, то есть события, о которых никто не узнает.
                let status = read32(port, PX_IS);
                write32(port, PX_IS, status);
            }
            write32(base, HBA_IS, pending);
        }
    }
    crate::sched::wake_irq(IRQ_SOURCE);
}

/// Что могло пойти не так.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AhciError {
    /// BAR5 пуст или описывает пространство ввода-вывода.
    BadBar,
    /// Не удалось отобразить окно регистров.
    MapFailed,
    /// Нет памяти под структуры команд.
    NoMemory(DmaError),
    /// Порт не остановился или не запустился за отведённое время.
    PortTimeout,
    /// Команда не завершилась за отведённое время.
    CommandTimeout,
    /// Устройство сообщило об ошибке: значение `PxTFD`.
    Failed(u32),
    /// За портом не обычный диск: значение `PxSIG`.
    NotAta(u32),
    /// Диск отвечает, но говорит о себе несуразицу.
    BadIdentify,
    /// Сектор не 512 байт.
    UnsupportedSectorSize(u32),
    /// Запрос не кратен сектору или пуст.
    BadTransfer,
}

impl core::fmt::Display for AhciError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::BadBar => write!(f, "BAR5 is not a memory window"),
            Self::MapFailed => write!(f, "cannot map the register window"),
            Self::NoMemory(err) => write!(f, "no DMA memory: {err}"),
            Self::PortTimeout => write!(f, "the port did not settle in time"),
            Self::CommandTimeout => write!(f, "the command did not finish in time"),
            Self::Failed(tfd) => write!(f, "the device reported an error, PxTFD {tfd:#010x}"),
            Self::NotAta(sig) => write!(f, "not a plain ATA disk (signature {sig:#010x})"),
            Self::BadIdentify => write!(f, "IDENTIFY returned nothing usable"),
            Self::UnsupportedSectorSize(size) => write!(f, "sector size {size} is not supported"),
            Self::BadTransfer => write!(f, "transfer is empty or not a whole number of sectors"),
        }
    }
}

/// Диск за одним портом контроллера.
///
/// Портов у контроллера до 32, и каждый — самостоятельный носитель со своим
/// списком команд: общего состояния между ними нет, поэтому нет и общей
/// структуры контроллера, которую пришлось бы держать под замком. Окно
/// регистров отображено один раз на весь контроллер, а порт помнит адрес своей
/// части.
///
/// Сам порт — [`Port`] за `Arc`: чтения идут через него из нескольких потоков
/// сразу ([`disk::ParallelRead`]), запись и сброс — через этот объект под
/// замком носителя, но тем же порядком слотов.
pub struct AhciDisk {
    port: Arc<Port>,
    /// Номер порта — он же имя диска в журнале.
    port_index: usize,
    sectors: u64,
    /// Размер логического сектора, объявленный самим диском.
    sector_size: usize,
}

/// Сколько слотов команд драйвер ведёт одновременно (31.10.2026).
///
/// Было — один, слот 0: каждое чтение ждало предыдущее, и сотни потоков
/// Rider, взявших отказ страницы, стояли к диску в очередь. Несколько команд
/// сразу — только очередью NCQ (`READ/WRITE FPDMA QUEUED`, тег = слот):
/// обычные команды ATA устройство исключительные, и первая проба — четыре
/// слота с `READ DMA EXT` — в VirtualBox под нагрузкой кончалась командами,
/// которые не завершались никогда. Без NCQ (у контроллера или диска) — один
/// слот, как раньше. Четыре — не больше `CAP.NCS` и глубины очереди диска,
/// и это 1 МиБ буферов DMA на порт.
///
/// **Снова один (01.11).** Найдено и исправлено по дампу регистров:
/// завершение NCQ — по `PxSACT` (VirtualBox оставляет `PxCI`), явный флаг
/// исключительной команды, сброс порта с повтором ([`Port::run`]), чтения
/// в полёте не пересекаются ([`Port::acquire_range`]). С этим на ext2 в
/// VirtualBox — ни одной ошибки и чтение страницы 3,2 → 2,1 мс; но под
/// btrfs-состоянием эмуляция VirtualBox теряла команду очереди даже
/// единственную в полёте («CI 0x2 SACT 0x2»), а после сброса порта
/// отвечала отказом устройства (`TFD 0x171`) на всё. Стабильность важнее:
/// очередь включается здесь, когда будет железо (или эмуляция), на которой
/// её можно проверить.
const SLOTS: usize = 1;

/// Срок команды очереди NCQ (мс): обычно миллисекунды, за сроком — сброс
/// порта и повтор.
const QUEUED_TIMEOUT_MS: u64 = 2_000;

/// Слот команды: своя таблица (FIS и один элемент PRDT) и свой буфер данных.
struct Slot {
    table: DmaBuffer,
    data: DmaBuffer,
}

/// Порт: регистры, список команд и слоты — общий для всех, кто читает.
pub struct Port {
    /// Регистры порта.
    regs: VirtAddr,
    /// Список команд: 32 заголовка по 32 байта, заняты первые `slots.len()`.
    ///
    /// Буферы хранятся не потому, что нужны их адреса — те уже записаны в
    /// регистры порта, — а потому, что освобождение буфера, на который смотрит
    /// работающее устройство, отдало бы его следующему просителю. Пока живёт
    /// диск, живут и они.
    command_list: DmaBuffer,
    /// Область, куда контроллер складывает ответы устройства.
    #[allow(dead_code)]
    received_fis: DmaBuffer,
    slots: Vec<Slot>,
    /// Занятые слоты, по биту на слот.
    busy: AtomicU32,
    /// Ярлык прерывания, если контроллер согласился его присылать. `None` —
    /// ждём холостым циклом, как ядро ждало всегда.
    irq: Option<u32>,
    sectors: u64,
    sector_size: usize,
    /// Чтение и запись — очередью NCQ (несколько слотов). Иначе слот один.
    ncq: bool,
    /// Порт занят целиком командой вне очереди ([`Port::acquire_all`]).
    exclusive: core::sync::atomic::AtomicBool,
    /// Команда вне очереди ждёт пустого порта: новые чтения не берут слоты,
    /// иначе поток чтений не дал бы ей места никогда.
    draining: core::sync::atomic::AtomicBool,
    /// Сколько раз порт сбрасывали после отказа ([`Port::recover`]).
    resets: AtomicU32,
    /// Идёт сброс порта: команды не выдаются.
    recovering: core::sync::atomic::AtomicBool,
    /// Секторы чтения в полёте по слотам (`(0, 0)` — свободен).
    ranges: crate::sync::SpinLock<[(u64, u64); SLOTS]>,
}

/// Найти контроллеры AHCI и поднять все диски, какие за ними есть.
///
/// Возвращает пустой вектор, если контроллера нет: машина без SATA — это
/// обычная машина, а не отказ.
///
/// # Safety
///
/// Ядро должно исполняться на собственных таблицах страниц.
pub unsafe fn probe(root: &pci::Root) -> Vec<AhciDisk> {
    let mut disks = Vec::new();

    // SAFETY: контракт функции.
    let Some(device) = (unsafe {
        pci::find_by_class(root, CLASS_STORAGE, SUBCLASS_SATA, PROG_IF_AHCI)
    }) else {
        return disks;
    };

    // SAFETY: контракт функции.
    match unsafe { attach(&device, &mut disks) } {
        Ok(()) => crate::devices::claim(device.address, "ahci"),
        Err(err) => kprintln!("  ahci        : controller found but unusable: {err}"),
    }
    disks
}

/// Поднять контроллер и все его порты с дисками.
///
/// # Safety
///
/// См. [`probe`].
unsafe fn attach(device: &Device, disks: &mut Vec<AhciDisk>) -> Result<(), AhciError> {
    // Тот же порядок, что у virtio-blk, и по той же причине: при сброшенном
    // бите Memory Space чтения регистров возвращают все единицы, а записи
    // пропадают — драйвер выглядит работающим ровно до момента, когда данные не
    // приходят. Прошивка ArmVirtQemu оставляет бит сброшенным, OVMF нет.
    //
    // SAFETY: bus master безопасен до того, как контроллеру сообщены адреса
    // структур и запущен порт; ниже это делается по порядку.
    unsafe { device.enable_bus_master() };

    let abar = device.memory_bar(5).ok_or(AhciError::BadBar)?;
    // SAFETY: контракт функции; окно регистров отображается как память
    // устройства, см. `map_window`.
    let base = unsafe { map_window(abar) }?;

    // SAFETY: окно отображено выше, смещения — из спецификации AHCI.
    let (cap, version, ports) = unsafe { (read32(base, HBA_CAP), read32(base, HBA_VS), read32(base, HBA_PI)) };

    // Включить режим AHCI обязательно **до** чтения чего-либо про порты: пока
    // `AE` сброшен, контроллер вправе показывать регистры совместимости с IDE,
    // и разбирать их как AHCI — читать мусор с уверенным видом.
    //
    // SAFETY: см. выше.
    unsafe {
        let ghc = read32(base, HBA_GHC);
        if ghc & GHC_AE == 0 {
            write32(base, HBA_GHC, ghc | GHC_AE);
        }
    }

    kprintln!(
        "  ahci        : version {}.{}, {} port(s), ports mask {:#010x}{}",
        version >> 16,
        (version >> 8) & 0xFF,
        (cap & CAP_NP_MASK) + 1,
        ports,
        if cap & CAP_S64A == 0 { ", 32-bit addressing only" } else { "" },
    );

    // Прерывание поднимается до запуска портов: `PxIE` пишется в `start`, и к
    // этому моменту уже должно быть известно, писать туда что-то или ноль.
    // SAFETY: окно отображено, режим AHCI включён выше.
    let irq = unsafe { enable_interrupts(device, base) };
    // Слотов команд у контроллера — `CAP.NCS + 1`.
    let slots = ((cap >> 8) & 0x1F) as usize + 1;

    for index in 0..MAX_PORTS {
        if ports & (1 << index) == 0 {
            continue;
        }
        let port = VirtAddr::new(base.as_usize() + PORT_BASE + index * PORT_STRIDE);

        // SAFETY: окно отображено, смещение порта внутри него — маска `PI` не
        // может назвать порт за пределами 32.
        let ssts = unsafe { read32(port, PX_SSTS) };
        let det = ssts & SSTS_DET_MASK;
        let ipm = (ssts >> SSTS_IPM_SHIFT) & SSTS_IPM_MASK;
        if det != SSTS_DET_PRESENT || ipm != SSTS_IPM_ACTIVE {
            continue;
        }

        // SAFETY: контракт функции.
        match unsafe { AhciDisk::start(port, index, irq, slots, cap & CAP_SNCQ != 0) } {
            Ok(disk) => {
                STARTED_PORTS.fetch_or(1 << index, core::sync::atomic::Ordering::Relaxed);
                kprintln!(
                    "  ahci        : port {index}: {} sectors of {} B ({} MiB), {}",
                    disk.sectors,
                    disk.sector_size,
                    disk.sectors * disk.sector_size as u64 / (1024 * 1024),
                    if disk.slots() > 1 { alloc::format!("NCQ, {} commands at once", disk.slots()) } else { alloc::format!("one command at a time") },
                );
                disks.push(disk);
            }
            Err(err) => kprintln!("  ahci        : port {index}: {err}"),
        }
    }

    Ok(())
}

/// Попросить контроллер присылать прерывания и подготовить их приём.
///
/// Возвращает ярлык для планировщика или `None`, если что-то из цепочки
/// недоступно: у контроллера нет MSI, у машины нет цели для него (GICv3 без
/// v2m), — тогда драйвер остаётся на холостом цикле и работает ровно как
/// раньше. Отказ здесь не ошибка и не повод не поднимать диск.
///
/// # Safety
///
/// `base` должен указывать на отображённое окно регистров контроллера.
unsafe fn enable_interrupts(device: &Device, base: VirtAddr) -> Option<u32> {
    let Some(msi) = device.msi() else {
        // Линия — сейчас, если контроллер прерываний уже заведён, иначе позже
        // (`late_interrupts`): на x86-64 I/O APIC заводится после дисков.
        // SAFETY: контракт функции.
        if let Some(source) = unsafe { enable_intx(device, base, false) } {
            return Some(source);
        }
        *PENDING_INTX.lock() = Some((*device, base.as_usize()));
        return None;
    };
    let Some((address, data)) = crate::arch::interrupts::alloc_msi(on_interrupt) else {
        kprintln!("  ahci        : no MSI target on this machine; completions will be spun on");
        return None;
    };

    // Адрес окна кладётся **до** разрешения доставки: прерывание может прийти
    // сразу после записи в `Message Control`, а обработчик без адреса не снимет
    // признак у порта.
    CONTROLLER.store(base.as_usize(), core::sync::atomic::Ordering::Relaxed);

    // SAFETY: контракт функции; обработчик поставлен `alloc_msi` выше.
    unsafe {
        // Признаки, накопленные прошивкой, снимаются до разрешения: иначе
        // первое же прерывание придёт за событие, которого мы не видели.
        write32(base, HBA_IS, u32::MAX);
        device.set_msi_vector(&msi, address, data);
        let ghc = read32(base, HBA_GHC);
        write32(base, HBA_GHC, ghc | GHC_IE);
    }

    kprintln!(
        "  ahci        : MSI -> {address:#018x} data {data:#x}, completions arrive by interrupt"
    );
    Some(IRQ_SOURCE)
}

/// Контроллер без MSI, которому линия не досталась при подъёме: устройство и
/// окно регистров. Берётся [`late_interrupts`].
static PENDING_INTX: crate::sync::SpinLock<Option<(Device, usize)>> = crate::sync::SpinLock::new(None);

/// Порты, поднятые `probe`, — им `late_interrupts` разрешает события.
static STARTED_PORTS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// Прерывания включены поздно, по линии `INTx`: ждущий читает это в момент
/// ожидания, а не из настройки диска при подъёме.
static LATE_INTX: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Дать линию контроллеру без MSI, если при подъёме дисков контроллер
/// прерываний ещё не был заведён (фаза 68i). Зовётся после него.
pub fn late_interrupts() {
    let Some((device, base)) = PENDING_INTX.lock().take() else {
        return;
    };
    let base = VirtAddr::new(base);
    // SAFETY: окно отображено при подъёме и живёт всё время работы ядра.
    if unsafe { enable_intx(&device, base, true) }.is_none() {
        return;
    }
    let ports = STARTED_PORTS.load(core::sync::atomic::Ordering::Relaxed);
    for index in 0..MAX_PORTS {
        if ports & (1 << index) == 0 {
            continue;
        }
        let port = VirtAddr::new(base.as_usize() + PORT_BASE + index * PORT_STRIDE);
        // SAFETY: см. выше; порт поднят `probe`.
        unsafe {
            write32(port, PX_IS, u32::MAX);
            write32(port, PX_IE, PORT_INTERRUPTS);
        }
    }
    LATE_INTX.store(true, core::sync::atomic::Ordering::Release);
}

/// Линия `INTx` для контроллера без MSI (фаза 68i) — как у e1000.
///
/// У AHCI VirtualBox (`8086:2829`) MSI нет вовсе, и до этой фазы диск там
/// ждал завершения холостым циклом. Линия теперь известна и там (`_PRT`-метод
/// и «чёрный ход» PIIX3 в `irq::routing`). Обработчик снимает признаки у
/// портов и у контроллера — для уровневой линии это условие работы, — а на
/// общей линии, если `HBA_IS` пуст, ничего не трогает.
///
/// # Safety
///
/// См. [`enable_interrupts`].
unsafe fn enable_intx(device: &Device, base: VirtAddr, last_try: bool) -> Option<u32> {
    // Окно и снятые признаки — до разрешения линии: прерывание может прийти
    // сразу, и обработчик без окна не снял бы уровень.
    CONTROLLER.store(base.as_usize(), core::sync::atomic::Ordering::Relaxed);
    // SAFETY: контракт функции.
    unsafe { write32(base, HBA_IS, u32::MAX) };
    let Some(gsi) = crate::irq::routing::request(device, on_interrupt) else {
        CONTROLLER.store(0, core::sync::atomic::Ordering::Relaxed);
        if last_try {
            kprintln!("  ahci        : no MSI and no interrupt line known; completions will be spun on");
        }
        return None;
    };
    // SAFETY: контракт функции; обработчик линии стоит.
    unsafe {
        let ghc = read32(base, HBA_GHC);
        write32(base, HBA_GHC, ghc | GHC_IE);
    }
    kprintln!("  ahci        : no MSI; INTx on GSI {gsi}, completions arrive by interrupt");
    Some(IRQ_SOURCE)
}

/// Отобразить окно регистров контроллера.
///
/// Отображается фиксированный кусок: общие регистры плюс область всех 32
/// портов. Спрашивать у устройства размер BAR нельзя без записи в него (см.
/// [`pci::Device::memory_bar`]), а больше, чем описано спецификацией, там всё
/// равно ничего нет.
///
/// # Safety
///
/// Ядро должно исполняться на собственных таблицах страниц.
unsafe fn map_window(phys: PhysAddr) -> Result<VirtAddr, AhciError> {
    let span = (PORT_BASE + MAX_PORTS * PORT_STRIDE).next_multiple_of(crate::mm::PAGE_SIZE);
    let virt = phys.to_direct_map();
    let flags = PageFlags::READ | PageFlags::WRITE | PageFlags::DEVICE;
    // SAFETY: условия делегированы вызывающему. Это регистры устройства:
    // семантика `DEVICE` обязательна, иначе кеш и переупорядочивание превратят
    // запись в `PxCI` в запись, которая случится когда-нибудь потом.
    unsafe { crate::arch::map_active(virt, phys, span, flags) }
        .map_err(|_| AhciError::MapFailed)?;
    Ok(virt)
}

impl AhciDisk {
    /// Подготовить порт и опознать диск за ним; `slots` — сколько слотов
    /// команд у контроллера (`CAP.NCS`).
    ///
    /// # Safety
    ///
    /// `port` должен указывать на отображённое окно регистров порта.
    unsafe fn start(regs: VirtAddr, port_index: usize, irq: Option<u32>, slots: usize, ncq: bool) -> Result<Self, AhciError> {
        // SAFETY: контракт функции.
        unsafe { stop(regs) }?;

        let command_list = dma::alloc(32 * 32).map_err(AhciError::NoMemory)?;
        let received_fis = dma::alloc(256).map_err(AhciError::NoMemory)?;
        let first = Slot {
            table: dma::alloc(0x80 + 16).map_err(AhciError::NoMemory)?,
            data: dma::alloc(MAX_TRANSFER).map_err(AhciError::NoMemory)?,
        };

        // SAFETY: контракт функции; буферы выделены и обнулены аллокатором DMA.
        unsafe {
            write32(regs, PX_CLB, command_list.phys().as_u64() as u32);
            write32(regs, PX_CLBU, (command_list.phys().as_u64() >> 32) as u32);
            write32(regs, PX_FB, received_fis.phys().as_u64() as u32);
            write32(regs, PX_FBU, (received_fis.phys().as_u64() >> 32) as u32);
            // Ошибки, накопленные прошивкой, сбрасываются записью единиц в те же
            // биты: иначе первая же проверка после команды увидит чужую ошибку и
            // объявит отказом наше исправное чтение.
            write32(regs, PX_SERR, u32::MAX);
            write32(regs, PX_IS, u32::MAX);
            // События порта разрешаются, только если прерывание действительно
            // настроено. Разрешить их без обработчика — верный способ получить
            // бесконечный уровневый прерыватель на общей линии.
            write32(regs, PX_IE, if irq.is_some() { PORT_INTERRUPTS } else { 0 });
        }

        // SAFETY: контракт функции.
        unsafe { start_port(regs) }?;

        // Подпись читается **после** запуска порта, и это не порядок ради
        // порядка. `PxSIG` заполняется тем, что устройство прислало первым
        // кадром после установления связи, — то есть только если область приёма
        // уже включена. На x86-64 этого не было видно: OVMF умеет SATA и
        // поднимает порт сам, так что к нашему приходу подпись уже стояла. На
        // `virt` прошивка контроллер не трогает вовсе, и порт с исправным диском
        // отвечал `0xFFFFFFFF` — «устройства нет» там, где оно есть.
        //
        // SAFETY: контракт функции.
        let sig = unsafe { read32(regs, PX_SIG) };
        if sig != SIG_ATA {
            // Привод CD (ATAPI) и порт-множитель отвечают другой подписью.
            // Пропустить их — не потеря: команды у них свои, и притвориться,
            // что это диск, значило бы читать с них мусор.
            return Err(AhciError::NotAta(sig));
        }

        let mut port = Port {
            regs,
            command_list,
            received_fis,
            slots: alloc::vec![first],
            busy: AtomicU32::new(0),
            irq,
            sectors: 0,
            sector_size: SECTOR_SIZE,
            ncq: false,
            exclusive: core::sync::atomic::AtomicBool::new(false),
            draining: core::sync::atomic::AtomicBool::new(false),
            resets: AtomicU32::new(0),
            recovering: core::sync::atomic::AtomicBool::new(false),
            ranges: crate::sync::SpinLock::new([(0, 0); SLOTS]),
        };
        let depth = port.identify()?;
        // NCQ — если умеют оба: контроллер (`CAP.SNCQ`) и диск (слово 76).
        port.ncq = ncq && depth > 1 && SLOTS > 1;
        let slots = if port.ncq { slots.min(depth) } else { 1 };
        // Остальные слоты — только у настоящего диска: окно DMA не
        // освобождается, и тратить его на привод CD незачем. Не хватило окна —
        // работаем на тех, что есть.
        for _ in 1..slots.clamp(1, SLOTS) {
            let (Ok(table), Ok(data)) = (dma::alloc(0x80 + 16), dma::alloc(MAX_TRANSFER)) else {
                break;
            };
            port.slots.push(Slot { table, data });
        }
        let (sectors, sector_size) = (port.sectors, port.sector_size);
        Ok(Self { port: Arc::new(port), port_index, sectors, sector_size })
    }

    /// Номер порта, за которым стоит этот диск.
    #[must_use]
    pub const fn port_index(&self) -> usize {
        self.port_index
    }

    /// Сколько слотов команд ведёт порт.
    #[must_use]
    pub fn slots(&self) -> usize {
        self.port.slots.len()
    }
}

impl Port {
    /// Спросить диск, что он такое.
    ///
    /// Нужны две вещи: сколько у него секторов и какого они размера. Первое
    /// лежит в словах 100–103 (48-битная ёмкость), второе приходится собирать из
    /// слова 106 и пары 117–118 — поле, которого у старых дисков нет, и тогда
    /// сектор равен 512 по умолчанию.
    fn identify(&mut self) -> Result<usize, AhciError> {
        let slot = self.acquire();
        let result = self.run(slot, ATA_IDENTIFY, 0, 0, IDENTIFY_BYTES, false);
        // SAFETY: буфер выделен на MAX_TRANSFER байт, читаются первые 512.
        let words: [u16; 256] = unsafe {
            let mut words = [0u16; 256];
            let src = self.slots[slot].data.as_ptr::<u16>();
            for (index, word) in words.iter_mut().enumerate() {
                *word = src.add(index).read_volatile();
            }
            words
        };
        self.release(slot);
        result?;

        let sectors = u64::from(words[100])
            | (u64::from(words[101]) << 16)
            | (u64::from(words[102]) << 32)
            | (u64::from(words[103]) << 48);
        if sectors == 0 {
            return Err(AhciError::BadIdentify);
        }

        // Слово 106 действительно, только если его старшие два бита равны 0b01;
        // иначе поле не заполнено, и о размере сектора диск ничего не сказал.
        let sector_size = if words[106] & 0xC000 == 0x4000 && words[106] & (1 << 12) != 0 {
            (u32::from(words[117]) | (u32::from(words[118]) << 16)) * 2
        } else {
            SECTOR_SIZE as u32
        };
        // Размер сектора принимается таким, каким его назвал диск: с Phase 26c
        // вся разметка считается в секторах носителя, и подгонять 4Kn под 512
        // больше не нужно — а именно подгонка и была бы потерей данных.
        if !disk::sector_size_supported(sector_size) {
            return Err(AhciError::UnsupportedSectorSize(sector_size));
        }

        self.sectors = sectors;
        self.sector_size = sector_size as usize;
        // Глубина очереди NCQ: слово 76 бит 8 — диск умеет NCQ, слово 75 биты
        // 4:0 — глубина минус один. Ноль — NCQ нет.
        let depth = if words[76] != 0xFFFF && words[76] & (1 << 8) != 0 {
            usize::from(words[75] & 0x1F) + 1
        } else {
            0
        };
        Ok(depth)
    }

    /// Ярлык, на котором можно спать, ожидая порт; `None` — ждать циклом
    /// (прерывания нет или планировщик ещё не запущен).
    fn sleep_source(&self) -> Option<u32> {
        self.irq
            .or_else(|| LATE_INTX.load(core::sync::atomic::Ordering::Acquire).then_some(IRQ_SOURCE))
            .filter(|_| crate::sched::is_running())
    }

    /// Занять свободный слот; все заняты — подождать.
    fn acquire(&self) -> usize {
        let all = (1u32 << self.slots.len()) - 1;
        loop {
            let busy = self.busy.load(Ordering::Acquire);
            let draining = self.draining.load(Ordering::Acquire);
            if busy & all != all && !draining {
                let slot = (!busy & all).trailing_zeros() as usize;
                if self
                    .busy
                    .compare_exchange(busy, busy | (1 << slot), Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    return slot;
                }
                continue;
            }
            match self.sleep_source() {
                // Слот освобождает задача, а не прерывание; она же будит
                // ждущих (`release`). Срок — на случай разминувшихся.
                Some(source) => crate::sched::block_on_irq_until(source, SLEEP_SLICE_MS, || {
                    self.busy.load(Ordering::Acquire) & all != all && !self.draining.load(Ordering::Acquire)
                }),
                None => core::hint::spin_loop(),
            }
        }
    }

    /// Занять слот под чтение `[lba, lba + sectors)`, не пересекающееся ни с
    /// одной командой в полёте: две команды очереди на одни и те же секторы
    /// (два потока дочитывают одну страницу) эмуляция VirtualBox отвергала
    /// отказом устройства, и повтор падал так же (01.11, btrfs-состояние).
    fn acquire_range(&self, lba: u64, sectors: u64) -> usize {
        if self.slots.len() == 1 {
            return self.acquire();
        }
        let end = lba + sectors;
        loop {
            let slot = self.acquire();
            {
                let mut ranges = self.ranges.lock();
                let clash = ranges.iter().enumerate().any(|(n, &(start, stop))| n != slot && start < end && lba < stop);
                if !clash {
                    ranges[slot] = (lba, end);
                    return slot;
                }
            }
            self.release(slot);
            match self.sleep_source() {
                Some(source) => crate::sched::block_on_irq_until(source, SLEEP_SLICE_MS, || {
                    !self.ranges.lock().iter().any(|&(start, stop)| start < end && lba < stop)
                }),
                None => core::hint::spin_loop(),
            }
        }
    }

    /// Занять порт целиком — для команды вне очереди (сброс кеша) при NCQ:
    /// такую команду нельзя выдавать, пока в очереди есть команды NCQ.
    /// Возвращает слот, в котором её выполнять.
    fn acquire_all(&self) -> usize {
        let all = (1u32 << self.slots.len()) - 1;
        loop {
            // Пока ждём — новые чтения слотов не берут (`draining`), и порт
            // опустеет за время уже выданных команд.
            if self.slots.len() > 1 {
                self.draining.store(true, Ordering::Release);
            }
            if self.busy.compare_exchange(0, all, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                self.exclusive.store(true, Ordering::Release);
                return 0;
            }
            match self.sleep_source() {
                Some(source) => crate::sched::block_on_irq_until(source, SLEEP_SLICE_MS, || {
                    self.busy.load(Ordering::Acquire) == 0
                }),
                None => core::hint::spin_loop(),
            }
        }
    }

    /// Освободить всё, занятое [`Port::acquire_all`].
    fn release_all(&self) {
        self.exclusive.store(false, Ordering::Release);
        self.draining.store(false, Ordering::Release);
        self.busy.store(0, Ordering::Release);
        if self.sleep_source().is_some() {
            crate::sched::wake_irq(IRQ_SOURCE);
        }
    }

    /// Освободить слот и разбудить ждущих свободного.
    fn release(&self, slot: usize) {
        if self.slots.len() > 1 {
            self.ranges.lock()[slot] = (0, 0);
        }
        self.busy.fetch_and(!(1 << slot), Ordering::AcqRel);
        if self.sleep_source().is_some() {
            crate::sched::wake_irq(IRQ_SOURCE);
        }
    }

    /// Выполнить одну команду в слоте `slot` (занятом вызывающим).
    ///
    /// `write` означает направление передачи: данные идут от нас к устройству.
    /// Флаг попадает в заголовок команды, и перепутать его — значит записать
    /// туда, откуда собирались читать.
    fn run(
        &self,
        slot: usize,
        command: u8,
        lba: u64,
        count: u16,
        bytes: usize,
        write: bool,
    ) -> Result<(), AhciError> {
        // Отказ или потерянная команда — сброс порта и повтор (01.11: в
        // VirtualBox команда очереди изредка не завершается, а после ошибки
        // порт без сброса отказывал на всё подряд). Команда, ждавшая во время
        // чужого сброса, тоже повторяется: её «готово» после сброса ничего
        // не значит — сброс снимает все биты.
        const ATTEMPTS: usize = 3;
        let mut last = Err(AhciError::CommandTimeout);
        for attempt in 0..ATTEMPTS {
            self.wait_recovery();
            let epoch = self.resets.load(Ordering::Acquire);
            match self.issue(slot, command, lba, count, bytes, write) {
                Ok(()) if self.resets.load(Ordering::Acquire) == epoch => return Ok(()),
                Ok(()) => last = Err(AhciError::CommandTimeout),
                Err(err) => {
                    last = Err(err);
                    if attempt + 1 < ATTEMPTS {
                        self.recover(epoch);
                    }
                }
            }
        }
        last
    }

    /// Дождаться конца чужого сброса порта.
    fn wait_recovery(&self) {
        while self.recovering.load(Ordering::Acquire) {
            core::hint::spin_loop();
        }
    }

    /// Сбросить порт после отказа (один раз на эпоху: кто опоздал — просто
    /// повторит команду): остановить, снять ошибки, пересобрать связь и
    /// запустить заново.
    fn recover(&self, seen: u32) {
        loop {
            if self.resets.load(Ordering::Acquire) != seen {
                return;
            }
            if self.recovering.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                break;
            }
            core::hint::spin_loop();
        }
        if self.resets.load(Ordering::Acquire) == seen {
            // SAFETY: окно порта отображено всё время жизни диска; список
            // команд и область ответов остаются прежними (их адреса в
            // регистрах порта сброс не трогает).
            let result = unsafe {
                let _ = stop(self.regs);
                write32(self.regs, PX_SERR, u32::MAX);
                write32(self.regs, PX_IS, u32::MAX);
                start_port(self.regs)
            };
            kprintln!("ahci: port reset after a failed command ({})", if result.is_ok() { "ok" } else { "failed" });
            self.resets.fetch_add(1, Ordering::AcqRel);
        }
        self.recovering.store(false, Ordering::Release);
    }

    /// Выдать команду и дождаться её (одна попытка, см. [`Port::run`]).
    fn issue(
        &self,
        slot: usize,
        command: u8,
        lba: u64,
        count: u16,
        bytes: usize,
        write: bool,
    ) -> Result<(), AhciError> {
        let table = self.slots[slot].table;
        let data = self.slots[slot].data;
        let queued = matches!(command, ATA_READ_FPDMA | ATA_WRITE_FPDMA);
        // Заголовок команды слота.
        //
        // SAFETY: список команд выделен на 32 заголовка по 32 байта; слот
        // занят вызывающим, и этот заголовок больше никто не пишет.
        unsafe {
            let header = self.command_list.as_ptr::<u32>().add(slot * 8);
            // Длина FIS в двойных словах (пять), направление, и один элемент
            // PRDT в старшей половине слова.
            let mut dw0 = 5u32;
            if write {
                dw0 |= 1 << 6;
            }
            if bytes > 0 {
                dw0 |= 1 << 16;
            }
            header.write_volatile(dw0);
            // Сколько байт передано — заполняет контроллер; обнуляется, чтобы
            // прошлое значение не было принято за нынешнее.
            header.add(1).write_volatile(0);
            header.add(2).write_volatile(table.phys().as_u64() as u32);
            header.add(3).write_volatile((table.phys().as_u64() >> 32) as u32);
            for index in 4..8 {
                header.add(index).write_volatile(0);
            }
        }

        // FIS команды и элемент PRDT.
        //
        // SAFETY: таблица выделена на FIS (0x80 байт с запасом) и один элемент
        // PRDT сразу за ней; она принадлежит слоту.
        unsafe {
            let fis = table.as_ptr::<u8>();
            for index in 0..0x80usize {
                fis.add(index).write_volatile(0);
            }
            fis.write_volatile(FIS_TYPE_H2D);
            fis.add(1).write_volatile(FIS_H2D_COMMAND);
            fis.add(2).write_volatile(command);
            fis.add(4).write_volatile(lba as u8);
            fis.add(5).write_volatile((lba >> 8) as u8);
            fis.add(6).write_volatile((lba >> 16) as u8);
            // Бит 6 — адресация LBA. Без него диск поймёт номер сектора как
            // «цилиндр, головка, сектор», то есть прочитает не то, что просили.
            fis.add(7).write_volatile(0x40);
            fis.add(8).write_volatile((lba >> 24) as u8);
            fis.add(9).write_volatile((lba >> 32) as u8);
            fis.add(10).write_volatile((lba >> 40) as u8);
            if queued {
                // NCQ: число секторов — в поле «features», тег — в старших
                // пяти битах поля «count».
                fis.add(3).write_volatile(count as u8);
                fis.add(11).write_volatile((count >> 8) as u8);
                fis.add(12).write_volatile((slot as u8) << 3);
            } else {
                fis.add(12).write_volatile(count as u8);
                fis.add(13).write_volatile((count >> 8) as u8);
            }

            if bytes > 0 {
                let prdt = fis.add(0x80).cast::<u32>();
                prdt.write_volatile(data.phys().as_u64() as u32);
                prdt.add(1).write_volatile((data.phys().as_u64() >> 32) as u32);
                prdt.add(2).write_volatile(0);
                // Счётчик байт хранится «на единицу меньше» — ноль означает один
                // байт, а не пустую передачу.
                prdt.add(3).write_volatile((bytes as u32 - 1) & 0x003F_FFFF);
            }
        }

        // Всё, что устройство прочитает, записано; только теперь можно
        // разрешать ему читать.
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);

        // SAFETY: окно порта отображено.
        unsafe {
            // Прошлые признаки и ожидание «не занят» — только когда в полёте нет
            // других команд: при соседях `BSY` — норма, а их признаки снимает
            // обработчик прерывания.
            // Порт целиком наш — отмечено явно: «все слоты заняты» бывает и
            // у четырёх обычных чтений сразу, и ждать тогда «не занят» —
            // значит ждать, пока закончат соседи (таймаут, 31.10).
            let busy = self.busy.load(Ordering::Acquire);
            if busy == 1 << slot || self.exclusive.load(Ordering::Acquire) {
                write32(self.regs, PX_IS, u32::MAX);
                wait_not_busy(self.regs, PORT_TIMEOUT_MS)?;
            }
            // Команде NCQ тег — в `PxSACT` до `PxCI`. В обоих регистрах
            // единица ставит бит, ноль ничего не трогает — соседние слоты
            // запись своего бита не задевает.
            if queued {
                // Бит слота в `PxCI` от прошлой команды очереди мог ещё стоять
                // (VirtualBox снимает его не сразу), а запись поверх стоящего
                // бита контроллер вправе не заметить — дождаться, пока снимется.
                let deadline = time::uptime_ms() + PORT_TIMEOUT_MS;
                while read32(self.regs, PX_CI) & (1 << slot) != 0 && time::uptime_ms() < deadline {
                    core::hint::spin_loop();
                }
                write32(self.regs, PX_SACT, 1 << slot);
            }
            write32(self.regs, PX_CI, 1 << slot);
        }

        // SAFETY: см. выше.
        unsafe { self.wait_for_completion(slot, queued) }?;

        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// Дождаться, пока контроллер снимет бит слота, и проверить, чем кончилось.
    ///
    /// Ждать можно двумя способами, и выбор делается один раз на команду, а не
    /// на каждом обороте: либо сном до прерывания, либо холостым циклом. Второй
    /// нужен не только машинам без MSI — корень монтируется до запуска
    /// планировщика, и до этого момента засыпать не на чем.
    ///
    /// # Safety
    ///
    /// Окно порта должно быть отображено.
    unsafe fn wait_for_completion(&self, slot: usize, queued: bool) -> Result<(), AhciError> {
        // Команда очереди, потерянная эмуляцией, ждётся недолго: за сроком —
        // сброс порта и повтор ([`Port::run`]), а не десять секунд стояния.
        let deadline = time::uptime_ms() + if queued { QUEUED_TIMEOUT_MS } else { COMMAND_TIMEOUT_MS };
        let sleep = self.sleep_source();
        let bit = 1u32 << slot;
        // Команда NCQ закончена, когда устройство сняло её тег в `PxSACT`;
        // `PxCI` снимается раньше — как только команда принята в очередь.
        let pending = if queued { PX_SACT } else { PX_CI };
        loop {
            // SAFETY: контракт функции.
            // Команда NCQ закончена по `PxSACT`, и только по нему, как у Linux
            // (libahci): VirtualBox снимает тег в `PxSACT`, а бит `PxCI` оставляет
            // (01.11: «CI 0x8 SACT 0x0» у завершённой команды — и таймаут).
            let (ci, is, tfd) = unsafe {
                (read32(self.regs, pending), read32(self.regs, PX_IS), read32(self.regs, PX_TFD))
            };
            // Ошибка проверяется раньше завершения: при отказе устройство может
            // и не снять бит слота, и ожидание превратилось бы в таймаут с
            // невнятным сообщением вместо конкретного «диск ответил ошибкой».
            if is & IS_TFES != 0 || tfd & TFD_ERR != 0 {
                static SAID: AtomicU32 = AtomicU32::new(0);
                if SAID.fetch_add(1, Ordering::Relaxed) < 20 {
                    // SAFETY: контракт функции.
                    unsafe {
                        kprintln!(
                            "ahci: error slot {slot} queued {queued}: CI {:#x} SACT {:#x} IS {:#x} TFD {tfd:#x} SERR {:#x} busy {:#x}",
                            read32(self.regs, PX_CI),
                            read32(self.regs, PX_SACT),
                            is,
                            read32(self.regs, PX_SERR),
                            self.busy.load(Ordering::Acquire)
                        );
                    }
                }
                return Err(AhciError::Failed(tfd));
            }
            if ci & bit == 0 {
                return Ok(());
            }
            if time::uptime_ms() >= deadline {
                // Что видит контроллер в этот момент — для разбора зависаний
                // очереди в VirtualBox (31.10–01.11).
                // SAFETY: контракт функции.
                unsafe {
                    kprintln!(
                        "ahci: timeout slot {slot} queued {queued}: CI {:#x} SACT {:#x} IS {:#x} TFD {:#x} SERR {:#x} CMD {:#x} busy {:#x}",
                        read32(self.regs, PX_CI),
                        read32(self.regs, PX_SACT),
                        read32(self.regs, PX_IS),
                        read32(self.regs, PX_TFD),
                        read32(self.regs, PX_SERR),
                        read32(self.regs, PX_CMD),
                        self.busy.load(Ordering::Acquire)
                    );
                }
                return Err(AhciError::CommandTimeout);
            }
            match sleep {
                Some(source) => {
                    let regs = self.regs;
                    // Условие проверяется ещё раз и уже под локом планировщика:
                    // между проверкой выше и засыпанием прерывание могло прийти,
                    // и без этой проверки задача уснула бы после того, как её
                    // разбудили. Читать регистры так безопасно — чтение ничего
                    // не снимает, в отличие от кольца завершений virtio.
                    crate::sched::block_on_irq_until(source, SLEEP_SLICE_MS, || {
                        // SAFETY: окно порта отображено всё время жизни диска.
                        let (ci, is, tfd) = unsafe {
                            (read32(regs, pending), read32(regs, PX_IS), read32(regs, PX_TFD))
                        };
                        ci & bit == 0 || is & IS_TFES != 0 || tfd & TFD_ERR != 0
                    });
                }
                None => core::hint::spin_loop(),
            }
        }
    }

    /// Прочитать сектора в буфер вызывающего.
    ///
    /// Данные идут через буфер DMA слота, а не напрямую: срез вызывающего живёт
    /// в куче, которая не обязана быть физически непрерывной, — устройству же
    /// сообщается физический адрес. Ровно то же самое и по той же причине
    /// делает virtio-blk.
    pub fn read_sectors(&self, lba: u64, buf: &mut [u8]) -> Result<(), AhciError> {
        if buf.is_empty() || buf.len() % self.sector_size != 0 {
            return Err(AhciError::BadTransfer);
        }
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(MAX_TRANSFER);
            let sectors = chunk / self.sector_size;
            let at = lba + (done / self.sector_size) as u64;
            let slot = self.acquire_range(at, sectors as u64);
            let result = self.run(
                slot,
                if self.ncq { ATA_READ_FPDMA } else { ATA_READ_DMA_EXT },
                lba + (done / self.sector_size) as u64,
                sectors as u16,
                chunk,
                false,
            );
            if result.is_ok() {
                // SAFETY: буфер слота выделен на MAX_TRANSFER байт, `chunk` не
                // больше; слот наш до `release`.
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        self.slots[slot].data.as_ptr::<u8>(),
                        buf.as_mut_ptr().add(done),
                        chunk,
                    );
                }
            }
            self.release(slot);
            result?;
            done += chunk;
        }
        Ok(())
    }

    /// Записать сектора.
    pub fn write_sectors(&self, lba: u64, buf: &[u8]) -> Result<(), AhciError> {
        if buf.is_empty() || buf.len() % self.sector_size != 0 {
            return Err(AhciError::BadTransfer);
        }
        let mut done = 0usize;
        while done < buf.len() {
            let chunk = (buf.len() - done).min(MAX_TRANSFER);
            // Запись — на пустом порту, не вперемешку с чтениями очереди: в
            // VirtualBox запись среди чтений NCQ не завершалась никогда
            // (31.10.2026), а писать параллельно незачем — запись идёт из кэша
            // в фоне, ждут чтения.
            let slot = self.acquire_all();
            // SAFETY: буфер слота выделен на MAX_TRANSFER байт, `chunk` не
            // больше; порт наш до `release_all`.
            unsafe {
                core::ptr::copy_nonoverlapping(
                    buf.as_ptr().add(done),
                    self.slots[slot].data.as_ptr::<u8>(),
                    chunk,
                );
            }
            let result = self.run(
                slot,
                ATA_WRITE_DMA_EXT,
                lba + (done / self.sector_size) as u64,
                (chunk / self.sector_size) as u16,
                chunk,
                true,
            );
            self.release_all();
            result?;
            done += chunk;
        }
        Ok(())
    }

    /// Довести записи до носителя.
    ///
    /// В отличие от virtio-blk, где возможность сброса не согласована и
    /// устройство обязано писать немедленно, у диска ATA есть кеш записи, и
    /// команда сброса — единственное, что отделяет «записали» от «переживёт
    /// выключение питания». Для системы, которая обещает не терять данные при
    /// сбое питания, это не мелочь. Записи синхронны: к этому вызову все они
    /// уже завершены.
    pub fn flush_cache(&self) -> Result<(), AhciError> {
        // Сброс кеша — команда вне очереди: при NCQ — только на пустом порту.
        let slot = self.acquire_all();
        let result = self.run(slot, ATA_FLUSH_CACHE_EXT, 0, 0, 0, false);
        self.release_all();
        result
    }
}

impl disk::ParallelRead for Port {
    fn read_parallel(&self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        if lba + (buf.len() / self.sector_size) as u64 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        crate::sched::charge_disk(buf.len());
        self.read_sectors(lba, buf).map_err(|err| {
            kprintln!("ahci: read at LBA {lba} failed: {err}");
            disk::Error::Io
        })
    }

    fn idle(&self) -> bool {
        self.busy.load(Ordering::Acquire) == 0
    }
}

/// Остановить порт: контроллер не должен работать со списком команд, пока мы
/// меняем его адрес.
///
/// # Safety
///
/// Окно порта должно быть отображено.
unsafe fn stop(port: VirtAddr) -> Result<(), AhciError> {
    // SAFETY: контракт функции.
    unsafe {
        let cmd = read32(port, PX_CMD);
        write32(port, PX_CMD, cmd & !CMD_ST);
        wait_clear(port, PX_CMD, CMD_CR, PORT_TIMEOUT_MS)?;

        let cmd = read32(port, PX_CMD);
        write32(port, PX_CMD, cmd & !CMD_FRE);
        wait_clear(port, PX_CMD, CMD_FR, PORT_TIMEOUT_MS)?;
    }
    Ok(())
}

/// Запустить порт.
///
/// Порядок обратный остановке и он обязателен: приём ответов включается до
/// всего остального, иначе кадр, которым устройство представляется после сброса
/// линии, будет некуда положить — а из него берётся подпись, по которой диск
/// отличается от привода.
///
/// # Safety
///
/// См. [`stop`].
unsafe fn start_port(port: VirtAddr) -> Result<(), AhciError> {
    // SAFETY: контракт функции.
    unsafe {
        let cmd = read32(port, PX_CMD);
        write32(port, PX_CMD, cmd | CMD_FRE);

        reset_link(port)?;

        wait_not_busy(port, PORT_TIMEOUT_MS)?;
        let cmd = read32(port, PX_CMD);
        write32(port, PX_CMD, cmd | CMD_ST);
    }
    Ok(())
}

/// Пересобрать связь с устройством (COMRESET).
///
/// Нужно потому, что состояние порта до нас — не наше дело и не наша забота.
/// Прошивка могла поднять его (OVMF умеет SATA), могла не тронуть вовсе
/// (`ArmVirtQemu` не умеет), могла оставить наполовину настроенным. Сброс линии
/// приводит порт к состоянию, которое одинаково во всех трёх случаях, и
/// заставляет устройство представиться заново — а вместе с этим появляется
/// подпись в `PxSIG`.
///
/// # Safety
///
/// См. [`stop`]. Порт должен быть остановлен: сброс линии под работающей
/// обработкой команд — это команда, потерянная на полпути.
unsafe fn reset_link(port: VirtAddr) -> Result<(), AhciError> {
    // SAFETY: контракт функции.
    unsafe {
        let sctl = read32(port, PX_SCTL);
        write32(port, PX_SCTL, (sctl & !SCTL_DET_MASK) | SCTL_DET_RESET);
        // Спецификация требует держать сигнал не меньше миллисекунды. Две — с
        // запасом, и это единственная задержка во всём драйвере, которую
        // невозможно заменить ожиданием события: события ещё нет, устройство
        // как раз о себе и не заявило.
        spin_ms(2);
        write32(port, PX_SCTL, sctl & !SCTL_DET_MASK);

        let deadline = time::uptime_ms() + PORT_TIMEOUT_MS;
        loop {
            if read32(port, PX_SSTS) & SSTS_DET_MASK == SSTS_DET_PRESENT {
                break;
            }
            if time::uptime_ms() >= deadline {
                return Err(AhciError::PortTimeout);
            }
            core::hint::spin_loop();
        }

        // Сброс сам по себе поднимает биты ошибок связи — это не ошибки, а
        // след того, что мы только что сделали. Оставить их значило бы
        // объявить отказом первое же исправное чтение.
        write32(port, PX_SERR, u32::MAX);
    }
    Ok(())
}

/// Подождать указанное число миллисекунд по монотонным часам.
fn spin_ms(ms: u64) {
    let until = time::uptime_ms() + ms;
    while time::uptime_ms() < until {
        core::hint::spin_loop();
    }
}

/// Дождаться, пока в регистре погаснут указанные биты.
///
/// # Safety
///
/// См. [`stop`].
unsafe fn wait_clear(
    port: VirtAddr,
    offset: usize,
    mask: u32,
    timeout_ms: u64,
) -> Result<(), AhciError> {
    let deadline = time::uptime_ms() + timeout_ms;
    loop {
        // SAFETY: контракт функции.
        if unsafe { read32(port, offset) } & mask == 0 {
            return Ok(());
        }
        if time::uptime_ms() >= deadline {
            return Err(AhciError::PortTimeout);
        }
        core::hint::spin_loop();
    }
}

/// Дождаться, пока устройство перестанет быть занятым.
///
/// # Safety
///
/// См. [`stop`].
unsafe fn wait_not_busy(port: VirtAddr, timeout_ms: u64) -> Result<(), AhciError> {
    // SAFETY: контракт функции.
    unsafe { wait_clear(port, PX_TFD, TFD_BSY | TFD_DRQ, timeout_ms) }
}

// --- обращения к регистрам ---------------------------------------------------

/// # Safety
///
/// Адрес должен указывать в отображённое окно регистров.
unsafe fn read32(base: VirtAddr, offset: usize) -> u32 {
    // SAFETY: контракт функции. `volatile` обязателен: это регистры, и
    // компилятор не вправе ни выбросить чтение, ни повторить его.
    unsafe { (base.as_usize() as *const u8).add(offset).cast::<u32>().read_volatile() }
}

/// # Safety
///
/// См. [`read32`]. Запись меняет состояние устройства.
unsafe fn write32(base: VirtAddr, offset: usize, value: u32) {
    // SAFETY: контракт функции.
    unsafe { (base.as_usize() as *mut u8).add(offset).cast::<u32>().write_volatile(value) };
}

/// Мост к крейту `disk` — тот же трейт, что у virtio-blk, у образа на хосте и у
/// носителя прошивки в установщике. Именно он делает разбор GPT и чтение ext2
/// одинаковыми независимо от того, каким проводом подключён диск.
impl disk::BlockDevice for AhciDisk {
    fn sector_size(&self) -> u32 {
        self.sector_size as u32
    }

    fn sector_count(&self) -> u64 {
        self.sectors
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        disk::ParallelRead::read_parallel(&*self.port, lba, buf)
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
        if lba + (buf.len() / self.sector_size) as u64 > self.sectors {
            return Err(disk::Error::OutOfRange);
        }
        crate::sched::charge_disk(buf.len());
        self.port.write_sectors(lba, buf).map_err(|err| {
            kprintln!("ahci: write at LBA {lba} failed: {err}");
            disk::Error::Io
        })
    }

    fn flush(&mut self) -> disk::Result<()> {
        self.port.flush_cache().map_err(|err| {
            kprintln!("ahci: flush failed: {err}");
            disk::Error::Io
        })
    }

    fn parallel(&self) -> Option<Arc<dyn disk::ParallelRead>> {
        // Один слот — параллельности нет, и путь под замком ничем не хуже.
        (self.port.slots.len() > 1).then(|| Arc::clone(&self.port) as Arc<dyn disk::ParallelRead>)
    }
}

/// Отдать диск как объект трейта — в том виде, в каком его принимает
/// [`crate::block`].
impl AhciDisk {
    pub fn into_block_device(self) -> Box<dyn disk::BlockDevice + Send> {
        Box::new(self)
    }
}

// SAFETY: порт владеет своими буферами DMA и окном регистров, которое
// отображено на всё время жизни ядра. Общее между потоками — маска занятых
// слотов (атомарная) и регистры: каждый пишет только заголовок, таблицу и
// буфер своего слота и только бит своего слота в `PxCI` (запись нуля его не
// трогает). Поля, которые меняются, меняются до того, как порт стал общим.
unsafe impl Send for Port {}
// SAFETY: см. выше.
unsafe impl Sync for Port {}
