//! Блочные устройства: всё, что умеет читать и писать сектора.
//!
//! # Зачем понадобился слой
//!
//! До Phase 26a слова «диск» и «virtio-blk» в этом ядре означали одно и то же.
//! Корень искался на одном устройстве одного типа, и монтирование было написано
//! так, что другого просто не предполагалось: `Ext2Fs::mount` принимал
//! `VirtioBlk` по значению. Пока система жила в QEMU, это было не упрощением, а
//! правдой — другого диска там и нет.
//!
//! Правда кончилась ровно там, где систему понесли на чужую машину. VirtualBox
//! с настройками по умолчанию даёт SATA, ноутбук — NVMe, и в обоих случаях
//! установщик успешно пишет диск через Block I/O прошивки, а установленная
//! система своего корня не находит: драйвера нет. Установка в гипервизор
//! оказывалась дорогой в один конец.
//!
//! Слой поэтому состоит ровно из двух вещей, и обе — про **множественное
//! число**: список найденных носителей вместо одного устройства и поиск раздела
//! **по всем** носителям вместо «на том единственном». Всё остальное уже было:
//! трейт [`disk::BlockDevice`] существует с фазы 8a и покрыт тестами на хосте,
//! `ext2` работает через `&mut dyn BlockDevice` с самого начала. Драйверу диска
//! достаточно реализовать этот трейт, чтобы GPT и ext2 заработали на нём без
//! единой строчки нового кода.
//!
//! # Чего здесь нет
//!
//! Ни кеша, ни очереди запросов, ни разделения на «устройство» и «раздел» как
//! на отдельные объекты. Раздел здесь — это тройка «носитель, его первый сектор
//! и тип из GPT».
//!
//! Единственное, что появилось с фазы 32, — [`Shared`]: носитель больше не
//! достаётся первому нашедшему целиком. На одном диске теперь живут корень
//! слота, раздел состояния и ESP, и все три нужны системе одновременно.

pub mod ahci;
pub mod cache;
/// Card readers of the Linux driver host (22.12).
pub mod ldhost;
pub mod nvme;

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use disk::BlockDevice as _;

use crate::kprintln;
use crate::pci;
use crate::sync::Mutex;
use crate::virtio;

/// Каким проводом подключён носитель.
///
/// Нужно не для логики, а для журнала: «корень найден на диске» и «корень
/// найден на **втором порту SATA**» — разные сообщения для того, кто выясняет,
/// почему система не загрузилась.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    VirtioBlk,
    Ahci,
    Nvme,
}

impl Kind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::VirtioBlk => "virtio-blk",
            Self::Ahci => "ahci",
            Self::Nvme => "nvme",
        }
    }
}

/// Найденный носитель.
pub struct Disk {
    pub kind: Kind,
    /// Номер внутри своего контроллера: порт у AHCI, ноль у virtio-blk.
    pub unit: usize,
    pub device: Box<dyn disk::BlockDevice + Send>,
}

impl Disk {
    /// Ёмкость в секторах — то, что стоит напечатать при загрузке.
    #[must_use]
    pub fn sectors(&self) -> u64 {
        self.device.sector_count()
    }
}

/// Перечислить все носители, какие есть на шине.
///
/// Порядок опроса — от того, что вероятнее в среде разработки, к тому, что
/// вероятнее на чужой машине; на результат он не влияет, потому что раздел
/// ищется по типу GUID, а не по номеру диска. Отсутствие устройств не ошибка:
/// живой ISO работает без единого диска, и это его штатный режим.
///
/// # Safety
///
/// Ядро должно исполняться на собственных таблицах страниц.
pub unsafe fn probe_all(root: &pci::Root) -> Vec<Disk> {
    let mut disks = Vec::new();

    // Все, а не первый. Машина сразу после установки — это два диска: тот, на
    // который поставили, и тот, с которого ставили; корневой раздел есть
    // только на одном из них, и который из них первый на шине, не решает
    // никто. Ядро, смотревшее только на первый, оставалось на initrd и
    // выглядело так, будто установка не удалась.
    //
    // SAFETY: контракт функции.
    let virtio_disks = unsafe { virtio::blk::VirtioBlk::probe_all(root) };
    if virtio_disks.is_empty() {
        kprintln!("  disk        : no virtio-blk on this machine");
    }
    for (unit, device) in virtio_disks.into_iter().enumerate() {
        disks.push(Disk {
            kind: Kind::VirtioBlk,
            unit,
            device: Box::new(device),
        });
    }

    // SAFETY: контракт функции.
    for device in unsafe { ahci::probe(root) } {
        disks.push(Disk {
            kind: Kind::Ahci,
            unit: device.port_index(),
            device: device.into_block_device(),
        });
    }

    // SAFETY: контракт функции.
    for device in unsafe { nvme::probe(root) } {
        disks.push(Disk {
            kind: Kind::Nvme,
            unit: 0,
            device: device.into_block_device(),
        });
    }

    disks
}

/// Носитель со счётчиком обращений.
///
/// Счётчик был у virtio-blk и печатался при монтировании — не для красоты: это
/// единственное доказательство, что чтение действительно дошло до устройства, а
/// не было обслужено чем-то по дороге. Держать его в каждом драйвере значило бы
/// написать одно и то же трижды и получить три разных ответа на вопрос «что
/// считается запросом». Считает поэтому слой, одинаково для всех.
pub struct Counted {
    inner: Box<dyn disk::BlockDevice + Send>,
    requests: u64,
}

impl Counted {
    #[must_use]
    pub fn new(inner: Box<dyn disk::BlockDevice + Send>) -> Self {
        Self { inner, requests: 0 }
    }

    /// Сколько раз обращались к носителю.
    #[must_use]
    pub const fn requests(&self) -> u64 {
        self.requests
    }
}

impl disk::BlockDevice for Counted {
    fn sector_size(&self) -> u32 {
        self.inner.sector_size()
    }

    fn sector_count(&self) -> u64 {
        self.inner.sector_count()
    }

    fn is_read_only(&self) -> bool {
        self.inner.is_read_only()
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        self.requests += 1;
        self.inner.read(lba, buf)
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
        self.requests += 1;
        self.inner.write(lba, buf)
    }

    fn flush(&mut self) -> disk::Result<()> {
        self.inner.flush()
    }

    fn parallel(&self) -> Option<Arc<dyn disk::ParallelRead>> {
        self.inner.parallel()
    }
}

/// Носитель, которым пользуются несколько потребителей сразу.
///
/// # Зачем понадобился
///
/// С фазы 32 на одном диске живут четыре раздела, и три из них нужны системе
/// одновременно: корень слота, раздел состояния и ESP, куда пишется
/// подтверждение загрузки. Прежний порядок — «нашли раздел, забрали диск себе»
/// — работал ровно до тех пор, пока раздел был один.
///
/// Отдавать каждому потребителю свой драйвер нельзя: у контроллера одна очередь
/// запросов, и две независимые копии драйвера поверх неё — это два хозяина у
/// одного кольца дескрипторов. Поэтому драйвер один, а замок вокруг него общий.
///
/// # Порядок замков
///
/// Всегда «сначала файловая система, потом носитель». Цикла не возникает,
/// потому что обратного порядка не существует: носитель не знает ни об одной
/// файловой системе и ничего у них не спрашивает.
///
/// # Чтение без замка (31.10.2026)
///
/// Замок держался и всё время ожидания диска: сотни потоков Rider, взявших
/// отказ страницы, читали с диска строго по одному. Драйвер, умеющий вести
/// несколько команд сразу (AHCI), отдаёт [`disk::ParallelRead`] — чтения идут
/// через него мимо замка; запись и сброс по-прежнему под замком.
pub struct Shared {
    inner: Arc<Mutex<Counted>>,
    parallel: Option<Arc<dyn disk::ParallelRead>>,
}

impl Shared {
    #[must_use]
    pub fn new(device: Box<dyn disk::BlockDevice + Send>) -> Self {
        let parallel = device.parallel();
        Self { inner: Arc::new(Mutex::new(Counted::new(device))), parallel }
    }

    /// Сколько раз обращались к носителю — суммарно, всеми, кто его делит.
    #[must_use]
    pub fn requests(&self) -> u64 {
        self.inner.lock().requests()
    }

    /// Тот же носитель (21.12, «Управление дисками»): обёртки одного диска
    /// делят замок и счётчик.
    #[must_use]
    pub fn same(&self, other: &Shared) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Use the device without waiting for anybody (29.11, the panic dump):
    /// `None` - it is busy (its lock is held, or a parallel read is in
    /// flight) and `body` did not run. The lock stays taken on purpose: the
    /// machine reboots next, and releasing it could call the scheduler.
    pub fn try_use_now<R>(&self, body: impl FnOnce(&mut dyn disk::BlockDevice) -> R) -> Option<R> {
        if self.parallel.as_ref().is_some_and(|parallel| !parallel.idle()) {
            return None;
        }
        let mut guard = self.inner.try_lock()?;
        let result = body(&mut *guard);
        core::mem::forget(guard);
        Some(result)
    }
}

impl Clone for Shared {
    fn clone(&self) -> Self {
        Self { inner: Arc::clone(&self.inner), parallel: self.parallel.clone() }
    }
}

impl disk::BlockDevice for Shared {
    fn sector_size(&self) -> u32 {
        self.inner.lock().sector_size()
    }

    fn sector_count(&self) -> u64 {
        self.inner.lock().sector_count()
    }

    fn is_read_only(&self) -> bool {
        self.inner.lock().is_read_only()
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        match &self.parallel {
            Some(parallel) => parallel.read_parallel(lba, buf),
            None => self.inner.lock().read(lba, buf),
        }
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
        self.inner.lock().write(lba, buf)
    }

    fn flush(&mut self) -> disk::Result<()> {
        self.inner.lock().flush()
    }

    fn parallel(&self) -> Option<Arc<dyn disk::ParallelRead>> {
        self.parallel.clone()
    }
}

/// Раздел: носитель и сектор, с которого он начинается.
pub struct Partition {
    pub device: Shared,
    pub first_lba: u64,
    /// Сколько секторов занимает раздел.
    pub sectors: u64,
    /// Тип раздела из GPT — по нему его и опознали.
    pub type_guid: disk::guid::Guid,
    /// Откуда он взялся — для журнала.
    pub source: &'static str,
    pub unit: usize,
}

/// Найти на любом из носителей раздел заданного в GPT типа.
///
/// Носители перебираются по очереди, и первый подошедший забирается **вместе с
/// устройством**: файловой системе нужно владеть диском, а раздавать один диск
/// двум владельцам незачем — точка монтирования пока одна.
///
/// Диск без таблицы разделов пропускается молча в том смысле, что это не
/// ошибка: у установочного носителя её и не должно быть. Сама причина при этом
/// печатается — молчаливый пропуск и есть то, из-за чего «система не видит
/// диск» превращается в вечер отладки.
pub fn scan(disks: Vec<Disk>) -> Vec<Partition> {
    let mut found = Vec::new();

    for candidate in disks {
        let name = candidate.kind.name();
        let unit = candidate.unit;
        // Носитель оборачивается в общий замок **до** чтения таблицы: с этого
        // момента им пользуются все, кому достанется хоть один его раздел.
        let mut device = Shared::new(candidate.device);
        // Каждый диск — в «Управление дисками» (21.12), и чистый тоже: на
        // нём создают новую таблицу.
        crate::diskmgr::register(name, unit, device.clone(), false);

        let table = match disk::gpt::read_either(&mut device) {
            Ok((table, disk::gpt::Which::Primary)) => table,
            // Основная копия недописана (обрыв питания посреди правки
            // таблицы), резервная цела: по ней.
            Ok((table, disk::gpt::Which::Backup)) => {
                kprintln!("  partitions  : {name} #{unit}: the primary GPT is damaged, using the backup copy");
                table
            }
            Err(err) => {
                kprintln!("  partitions  : {name} #{unit}: {err}");
                continue;
            }
        };
        let sector = device.sector_size() as usize;
        kprintln!(
            "  partitions  : {name} #{unit}: GPT {}, {} entries, {sector}-byte sectors",
            table.disk_guid,
            table.partitions.len(),
        );
        for partition in &table.partitions {
            kprintln!(
                "    part {}     : {} MiB at LBA {}, '{}'",
                partition.index + 1,
                partition.range().bytes(sector) / (1024 * 1024),
                partition.first_lba,
                partition.name_string(),
            );
            if found.try_reserve(1).is_err() {
                kprintln!("  partitions  : out of memory while listing partitions");
                return found;
            }
            if !windows_seen() && is_windows_partition(&mut device, partition.type_guid, partition.first_lba, sector) {
                WINDOWS_SEEN.store(true, core::sync::atomic::Ordering::Relaxed);
                kprintln!("  partitions  : {name} #{unit}: part {} is Windows' (its firmware clock is in local time)", partition.index + 1);
            }
            found.push(Partition {
                first_lba: partition.first_lba,
                sectors: partition.range().sectors(),
                type_guid: partition.type_guid,
                source: name,
                unit,
                device: device.clone(),
            });
        }
    }

    found
}

/// A disk of this machine carries Windows (24.11): its MSR or recovery
/// partition, or an NTFS data partition. Windows keeps the battery clock in
/// local time, so then [`crate::time`] reads it so by default.
static WINDOWS_SEEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

#[must_use]
pub fn windows_seen() -> bool {
    WINDOWS_SEEN.load(core::sync::atomic::Ordering::Relaxed)
}

/// Microsoft Reserved Partition — only Windows makes it.
const MSR_TYPE: disk::guid::Guid = disk::guid::Guid::new(0xE3C9_E316, 0x0B5C, 0x4DB8, [0x81, 0x7D, 0xF9, 0x2D, 0xF0, 0x02, 0x15, 0xAE]);
/// Windows Recovery Environment.
const WINRE_TYPE: disk::guid::Guid = disk::guid::Guid::new(0xDE94_BBA4, 0x06D1, 0x4D40, [0xA1, 0x6A, 0xBF, 0xD5, 0x01, 0x79, 0xD6, 0xAC]);
/// Microsoft Basic Data (NTFS, FAT, exFAT — the boot sector tells which).
const BASIC_DATA_TYPE: disk::guid::Guid = disk::guid::Guid::new(0xEBD0_A0A2, 0xB9E5, 0x4433, [0x87, 0xC0, 0x68, 0xB6, 0xB7, 0x26, 0x99, 0xC7]);

fn is_windows_partition(device: &mut Shared, type_guid: disk::guid::Guid, first_lba: u64, sector: usize) -> bool {
    if type_guid == MSR_TYPE || type_guid == WINRE_TYPE {
        return true;
    }
    if type_guid != BASIC_DATA_TYPE || !(512..=4096).contains(&sector) {
        return false;
    }
    let mut boot = alloc::vec![0u8; sector];
    // NTFS: OEM name «NTFS    » at byte 3 of the boot sector.
    device.read(first_lba, &mut boot).is_ok() && &boot[3..11] == b"NTFS    "
}

/// Взять из списка раздел заданного типа.
///
/// Клон, а не изъятие: один и тот же диск обслуживает несколько разделов, и
/// забрать его целиком под первый найденный — это ровно то, что перестало
/// работать с появлением четырёх разделов.
#[must_use]
pub fn take(found: &[Partition], type_guid: disk::guid::Guid) -> Option<Partition> {
    found.iter().find(|part| part.type_guid == type_guid).map(|part| Partition {
        device: part.device.clone(),
        first_lba: part.first_lba,
        sectors: part.sectors,
        type_guid: part.type_guid,
        source: part.source,
        unit: part.unit,
    })
}
