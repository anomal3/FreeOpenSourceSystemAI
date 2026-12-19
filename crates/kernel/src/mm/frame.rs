//! Аллокатор физических кадров на битовой карте.
//!
//! # Почему битовая карта
//!
//! Альтернатива — список свободных кадров, где заголовок хранится в самом
//! свободном кадре и отдельного хранилища не требует. Он проигрывает здесь по
//! двум причинам. Во-первых, выдача подряд идущих кадров (`allocate_contiguous`)
//! в списке вырождается в перебор с сортировкой, а битовая карта решает её
//! просмотром байтов. Во-вторых, список хранит указатели внутри самих свободных
//! кадров, то есть каждое выделение и освобождение обязано прочитать кадр по
//! физическому адресу — а физическая память до и после включения таблиц ядра
//! адресуется по-разному (см. `phys_offset` ниже), и лишние обращения к ней
//! ровно в момент, когда строятся таблицы страниц, — источник тонких ошибок.
//!
//! Цена битовой карты невелика: один бит на кадр, то есть 1/32768 от объёма
//! памяти. На машине с 512 МиБ это 131072 кадра и ровно 16 КиБ карты; на 4 ГиБ —
//! 128 КиБ. Время выделения предсказуемо, освобождение — сброс одного бита без
//! шанса разрушить структуру данных мусором в освобождаемом кадре.
//!
//! # Где живёт сама карта
//!
//! Кучи в момент инициализации ещё нет (она поднимается позже и поверх этого
//! аллокатора), поэтому положить карту некуда, кроме как в саму физическую
//! память. Инициализация выбирает самый крупный `Usable`-регион, размещает карту
//! в его начале и немедленно помечает занятыми те кадры, которые карта заняла
//! собой, — иначе аллокатор рано или поздно выдал бы кадр из-под собственной
//! структуры данных. Самый крупный, а не первый подходящий, — чтобы не съесть
//! целиком небольшой регион и не раздробить память сильнее необходимого.
//!
//! # Идентичное отображение и прямое
//!
//! [`init`] вызывается до того, как ядро включит свои таблицы страниц: пока
//! действует identity-отображение от прошивки, физический адрес совпадает с
//! виртуальным. После активации таблиц ядра это перестаёт быть общим правилом, и
//! к физической памяти надо обращаться через прямое отображение
//! (`PHYS_MAP_BASE + phys`, см. [`PhysAddr::to_direct_map`]). Аллокатор хранит
//! смещение [`BitmapFrameAllocator::phys_offset`], равное нулю до активации и
//! `PHYS_MAP_BASE` после; переключает его [`BitmapFrameAllocator::use_direct_map`],
//! который обязан вызвать код подкачки сразу после `activate()`.

use crate::kprintln;
use crate::mm::{
    FrameAllocator, FrameStats, PAGE_SHIFT, PAGE_SIZE, PHYS_MAP_BASE, PhysAddr, VirtAddr,
};
use crate::sync::SpinLock;
use boot_info::{BootInfo, MemoryKind};
use core::fmt;
use core::mem::{align_of, size_of};
use core::ptr;

/// Зеркало [`boot_info::MemoryRegion`], у которого все поля скалярные.
///
/// Ровно та же причина, что и у одноимённой структуры в `main.rs`: массив
/// регионов приходит по адресу из-за границы доверия, а у настоящего
/// `MemoryRegion` поле `kind` — `enum`, и восстановление его из повреждённой
/// памяти дало бы значение вне списка вариантов, то есть UB ещё до того, как мы
/// успели бы отвергнуть карту. `u64`/`u32` валидны при любом битовом узоре.
#[repr(C)]
#[derive(Clone, Copy)]
struct RawRegion {
    start: u64,
    len: u64,
    kind: u32,
    _reserved: u32,
}

const _: () = assert!(size_of::<RawRegion>() == size_of::<boot_info::MemoryRegion>());
const _: () = assert!(align_of::<RawRegion>() == align_of::<boot_info::MemoryRegion>());

const KIND_USABLE: u32 = MemoryKind::Usable as u32;

/// Регион не-памяти больше этого - окно устройства, карта кадров его не
/// покрывает (как `LARGE_DEVICE_WINDOW` прямого отображения).
const DEVICE_WINDOW: u64 = 64 * 1024 * 1024;

/// Сколько записей карты памяти ядро согласно обойти.
///
/// Реальные карты UEFI — десятки, изредка сотни записей. Абсурдное `len`
/// (повреждённый хэндофф, переполнение у загрузчика) не должно уводить нас
/// читать чужую память на гигабайты.
const MAX_REGIONS: u64 = 1024;

/// Верхняя граница физического адреса, который аллокатор берётся описывать.
///
/// Защита от повреждённой карты: регион с мусорным `start` мог бы потребовать
/// карту на терабайты. 1 ТиБ — это 256 Ми кадров и 32 МиБ битовой карты, заведомо
/// больше любой машины, на которую ядро сейчас рассчитано; всё, что окажется
/// выше, просто не будет управляться.
const MAX_TRACKED_PHYS: u64 = 1 << 40;

/// Почему не удалось поднять аллокатор кадров.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameInitError {
    /// Загрузчик передал пустую карту памяти.
    EmptyMemoryMap,
    /// Массив регионов лежит по невыровненному адресу.
    MisalignedMemoryMap,
    /// В карте нет ни одного `Usable`-региона.
    NoUsableMemory,
    /// Ни один `Usable`-регион не вмещает битовую карту.
    BitmapDoesNotFit { needed: usize },
}

impl fmt::Display for FrameInitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyMemoryMap => f.write_str("bootloader passed an empty memory map"),
            Self::MisalignedMemoryMap => f.write_str("memory region array is misaligned"),
            Self::NoUsableMemory => f.write_str("memory map describes no usable memory"),
            Self::BitmapDoesNotFit { needed } => {
                write!(f, "no usable region large enough for a {needed}-byte frame bitmap")
            }
        }
    }
}

/// Аллокатор физических кадров.
///
/// Бит на кадр: `1` — кадр занят или недоступен, `0` — свободен. Карта начинается
/// со всех единиц, и нули в ней появляются только там, где карта памяти явно
/// сказала [`MemoryKind::Usable`]. То есть неописанные дыры в физическом
/// адресном пространстве недоступны по умолчанию, а не по недосмотру.
///
/// # Инварианты
///
/// * `bitmap` указывает на `bitmap_bytes` байт физической памяти, доступных по
///   адресу `bitmap + phys_offset`;
/// * кадры, занятые самой картой, помечены в ней занятыми;
/// * `bitmap_bytes == frames.div_ceil(8)`.
pub struct BitmapFrameAllocator {
    /// Физический адрес битовой карты.
    bitmap: PhysAddr,
    bitmap_bytes: usize,
    /// Диапазон кадров, которые карта вообще описывает: `[0, frames)`.
    frames: usize,
    /// Первый кадр битовой карты и число занятых ею кадров — чтобы отличать
    /// попытку освободить служебную память от честного `free`.
    bitmap_first_frame: usize,
    bitmap_frames: usize,
    /// Сколько кадров попало в пул (все `Usable`), и сколько из них свободно.
    total: usize,
    free: usize,
    /// Смещение, по которому физическая память видна процессору прямо сейчас:
    /// `0` при identity-отображении от прошивки и `PHYS_MAP_BASE` после
    /// активации таблиц ядра. См. доккомментарий модуля.
    phys_offset: usize,
    /// С какого кадра начинать следующий поиск. Чисто оптимизация: без него
    /// каждое выделение начинало бы просмотр с нулевого кадра.
    cursor: usize,
    /// Кадр ниже 640 КиБ, отложенный под код запуска остальных процессоров.
    ///
    /// Откладывается при построении карты, а не просится потом, и это не
    /// предусмотрительность: поиск идёт от нулевого кадра, и первыми уходят
    /// именно младшие — под таблицы страниц и кучу. К тому моменту, когда ядро
    /// дойдёт до второго процессора, ниже мегабайта не останется ничего.
    ///
    /// Ниже мегабайта — требование x86-64, а не выбор: проснувшийся процессор
    /// исполняется в реальном режиме, и адрес его первой инструкции задаётся
    /// номером страницы в восьмибитном поле `SIPI`. На AArch64 оперативной
    /// памяти так низко нет вовсе, и поле остаётся пустым.
    low_frame: Option<PhysAddr>,
    /// Второй такой кадр — корень таблиц, на которых просыпается процессор
    /// (x86-64): `CR3` пишется ещё в 32-разрядном режиме, адрес обязан лежать
    /// ниже 4 ГБ, а у ядра в верхней половине нижней памяти в таблицах нет.
    low_root: Option<PhysAddr>,
    /// Счёт **лишних** владельцев кадра по номеру (фаза 71g: `fork` с
    /// копированием при записи) — `u16` на кадр, в кадрах самого пула.
    /// Заводится при первом разделении; ноль — у кадра один владелец, и
    /// `free` возвращает его в пул; больше нуля — `free` только уменьшает
    /// счёт.
    shares: Option<PhysAddr>,
    /// Номер кадра за концом последнего Usable-региона (20.11.2026) — длина
    /// таблицы [`Self::shares`]. Не [`Self::frames`]: тот считается по
    /// **всем** регионам, а QEMU q35 описывает зарезервированную дыру у
    /// 1 ТиБ — таблица на 2^28 кадров просила 512 МиБ подряд, и на машине с
    /// 512 МиБ её не было никогда: `fork` копировал каждую страницу вместо
    /// копирования при записи, а на 8 ГиБ таблица съедала 512 МиБ.
    usable_frames: usize,
}

/// Верхняя граница кадра под код запуска: 640 КиБ.
///
/// Мегабайт — предел адресации реального режима, но всё от `0xA0000` и выше —
/// видеопамять и ПЗУ старого PC, и прошивка описывает их не как память. Граница
/// здесь только страхует от карты, которая сказала бы иначе.
const LOW_FRAME_LIMIT: usize = 0xA0000 >> PAGE_SHIFT;

impl BitmapFrameAllocator {
    /// Построить аллокатор по карте памяти загрузчика.
    ///
    /// # Safety
    ///
    /// * `info` должен быть проверенным хэндоффом (magic/revision совпали), а его
    ///   `memory_map.ptr` — указывать на `memory_map.len` записей;
    /// * вызывать только пока действует identity-отображение прошивки: и массив
    ///   регионов, и выбранная под битовую карту память адресуются здесь
    ///   физическими адресами напрямую;
    /// * вызывать один раз: конструктор пишет в физическую память, ещё никому не
    ///   принадлежащую, и второй экземпляр раздавал бы те же самые кадры.
    pub unsafe fn new(info: &BootInfo) -> Result<Self, FrameInitError> {
        let map = &info.memory_map;
        if map.ptr == 0 || map.len == 0 {
            return Err(FrameInitError::EmptyMemoryMap);
        }
        if map.ptr % align_of::<RawRegion>() as u64 != 0 {
            return Err(FrameInitError::MisalignedMemoryMap);
        }

        let count = map.len.min(MAX_REGIONS) as usize;
        let base = map.ptr as *const RawRegion;

        // Проход 1: верхняя граница физической памяти и самый крупный
        // Usable-регион. Граница считается по ВСЕМ регионам, а не только по
        // usable: карта должна описывать и дыры тоже, иначе кадр, случайно
        // выданный из неописанной области, не с чем будет сверить.
        let mut top: u64 = 0;
        let mut usable_top: u64 = 0;
        let mut host_start: u64 = 0;
        let mut host_len: u64 = 0;
        for index in 0..count {
            // SAFETY: загрузчик заявил `len` записей по адресу `ptr`, индекс
            // ограничен `count <= len`, выравнивание проверено выше, память
            // BootloaderReclaimable ещё никем не переиспользована. Читаем
            // `RawRegion`, а не `MemoryRegion`, чтобы не создать enum вне
            // списка вариантов.
            let region = unsafe { ptr::read(base.add(index)) };
            // checked_add: `start` и `len` пришли снаружи, и повреждённая карта
            // не должна ронять ядро паникой переполнения внутри инициализации.
            let Some(end) = region.start.checked_add(region.len) else {
                continue;
            };
            // Окна устройств (18.12) - не память, и карта кадров их не
            // покрывает: то же правило, что у прямого отображения
            // (`paging.rs`, `LARGE_DEVICE_WINDOW`). Прошивка раннера GitHub
            // описала 64-битное окно PCI 0xfd00000000 + 12 ГиБ - до самого
            // `MAX_TRACKED_PHYS`, и карта на 1 ТиБ съела 32 МиБ из 109 МиБ
            // машины `filemap-big`: virtio-blk не нашёл 24 МиБ под кольца,
            // и система осталась на RAM-диске (облако 50274178664).
            let initrd = info.initrd.is_present()
                && region.start <= info.initrd.base
                && info.initrd.base.saturating_add(info.initrd.size) <= end;
            let window = region.kind != KIND_USABLE && region.len > DEVICE_WINDOW && !initrd;
            if !window {
                top = top.max(end.min(MAX_TRACKED_PHYS));
            }
            if region.kind == KIND_USABLE {
                usable_top = usable_top.max(end.min(MAX_TRACKED_PHYS));
            }
            if region.kind == KIND_USABLE && region.len > host_len {
                host_start = region.start;
                host_len = region.len;
            }
        }

        if host_len == 0 {
            return Err(FrameInitError::NoUsableMemory);
        }
        let frames = (top >> PAGE_SHIFT) as usize;
        if frames == 0 {
            return Err(FrameInitError::EmptyMemoryMap);
        }

        let bitmap_bytes = frames.div_ceil(8);
        let bitmap_span = bitmap_bytes.next_multiple_of(PAGE_SIZE);

        // Карта кладётся в начало выбранного региона. Нулевой кадр пропускается
        // намеренно: физический адрес 0 служит в хэндоффе признаком «значения
        // нет», и выдавать его наружу — напрашиваться на путаницу.
        let bitmap_phys = align_up_u64(host_start, PAGE_SIZE as u64).max(PAGE_SIZE as u64);
        let tail = host_start.saturating_add(host_len).saturating_sub(bitmap_phys);
        if tail < bitmap_span as u64 || bitmap_phys >= MAX_TRACKED_PHYS {
            return Err(FrameInitError::BitmapDoesNotFit { needed: bitmap_span });
        }

        let mut this = Self {
            bitmap: PhysAddr::new(bitmap_phys),
            bitmap_bytes,
            frames,
            bitmap_first_frame: (bitmap_phys >> PAGE_SHIFT) as usize,
            bitmap_frames: bitmap_span / PAGE_SIZE,
            total: 0,
            free: 0,
            // Конструктор работает при identity-отображении — смещения нет.
            phys_offset: 0,
            cursor: 0,
            low_frame: None,
            low_root: None,
            shares: None,
            usable_frames: ((usable_top >> PAGE_SHIFT) as usize).min(frames),
        };

        // Всё занято, пока карта памяти не докажет обратное.
        // SAFETY: `bitmap_phys .. + bitmap_span` целиком лежит внутри
        // Usable-региона (проверено выше), а при identity-отображении этот
        // физический диапазон читается и пишется по тому же адресу. Память
        // никому не принадлежит: аллокатора до этой строки не существовало.
        unsafe { ptr::write_bytes(this.bitmap_ptr(), 0xFF, bitmap_bytes) };

        // Проход 2: раздать нули кадрам из Usable-регионов.
        for index in 0..count {
            // SAFETY: см. проход 1.
            let region = unsafe { ptr::read(base.add(index)) };
            if region.kind != KIND_USABLE {
                // Всё остальное аллокатор не выдаёт никогда. Отдельно про
                // BootloaderReclaimable: несмотря на название, эта память занята
                // прямо сейчас — в ней лежат сам BootInfo, массив регионов,
                // который мы читаем в этом цикле, и массив сегментов ядра.
                // Выдать оттуда кадр — значит затереть карту памяти под собой.
                //
                // TODO(Phase 3): вернуть BootloaderReclaimable в пул после того,
                // как ядро скопирует BootInfo, регионы и сегменты в свои
                // структуры (в кучу), и убедится, что указателей в ту память не
                // осталось.
                continue;
            }
            this.release_region(region.start, region.len);
        }

        if this.total == 0 {
            return Err(FrameInitError::NoUsableMemory);
        }

        // Кадры, занятые самой битовой картой. Пометить их надо именно здесь,
        // сразу после раздачи нулей: до этой строки они выглядят свободными.
        for offset in 0..this.bitmap_frames {
            this.reserve(this.bitmap_first_frame + offset);
        }
        // Нулевой кадр: см. выбор `bitmap_phys` выше.
        this.reserve(0);

        // Кадр под код запуска остальных процессоров — самый старший свободный
        // ниже 640 КиБ, пока его не забрали таблицы страниц (см. `low_frame`).
        // Старший, а не первый: в самом низу реальный режим держит таблицу
        // векторов и область данных BIOS, и прошивка вправе описать их как
        // свободную память.
        let low_limit = LOW_FRAME_LIMIT.min(this.frames);
        if let Some(index) = (1..low_limit).rev().find(|&index| !this.is_used(index)) {
            this.reserve(index);
            this.low_frame = Some(frame_addr(index));
        }
        if let Some(index) = (1..low_limit).rev().find(|&index| !this.is_used(index)) {
            this.reserve(index);
            this.low_root = Some(frame_addr(index));
        }

        Ok(this)
    }

    /// Указатель на счётчик лишних владельцев кадра `index` (таблица есть).
    fn share_slot(&self, table: PhysAddr, index: usize) -> *mut u16 {
        (self.access(table).as_usize() as *mut u16).wrapping_add(index)
    }

    /// Отдать кадр ещё одному владельцу (фаза 71g). `false` — нельзя: таблицы
    /// не завести (памяти нет) или счёт упёрся в предел; тогда вызывающий
    /// копирует страницу.
    pub fn share(&mut self, frame: PhysAddr) -> bool {
        let index = (frame.as_u64() >> PAGE_SHIFT) as usize;
        // Кадры выше последнего Usable-региона пул не выдаёт — делить нечего.
        if index >= self.usable_frames || !self.is_used(index) {
            return false;
        }
        let table = match self.shares {
            Some(table) => table,
            None => {
                let pages = (self.usable_frames * 2).div_ceil(PAGE_SIZE);
                let Some(table) = self.allocate_contiguous(pages) else {
                    return false;
                };
                self.shares = Some(table);
                table
            }
        };
        let slot = self.share_slot(table, index);
        // SAFETY: таблица — `frames` счётчиков в кадрах, выданных под неё и
        // видных через нынешнее смещение доступа; индекс меньше `frames`.
        unsafe {
            if *slot == u16::MAX {
                return false;
            }
            *slot += 1;
        }
        true
    }

    /// Есть ли у кадра другие владельцы.
    #[must_use]
    pub fn is_shared(&self, frame: PhysAddr) -> bool {
        let index = (frame.as_u64() >> PAGE_SHIFT) as usize;
        match self.shares {
            // SAFETY: см. `share`.
            Some(table) if index < self.usable_frames => unsafe { *self.share_slot(table, index) > 0 },
            _ => false,
        }
    }

    /// Забрать кадр, отложенный под код запуска процессоров. Отдаётся один раз.
    pub fn take_low_frame(&mut self) -> Option<PhysAddr> {
        self.low_frame.take()
    }

    /// Забрать кадр под корень таблиц запуска процессоров. Отдаётся один раз.
    pub fn take_low_root(&mut self) -> Option<PhysAddr> {
        self.low_root.take()
    }

    /// Пометить свободными полные кадры, попадающие в `[start, start + len)`.
    fn release_region(&mut self, start: u64, len: u64) {
        let Some(end) = start.checked_add(len) else {
            return;
        };
        // Частичные кадры по краям не отдаём: регион, начавшийся в середине
        // страницы, делит её с чем-то, что usable не является.
        let first = align_up_u64(start, PAGE_SIZE as u64) >> PAGE_SHIFT;
        let last = (end >> PAGE_SHIFT).min(self.frames as u64);
        if first >= last {
            return;
        }
        for index in (first as usize)..(last as usize) {
            // Проверка `is_used` не только оптимизация: она делает функцию
            // идемпотентной, так что перекрывающиеся регионы в кривой карте не
            // раздуют счётчик свободных кадров.
            if self.is_used(index) {
                self.set_free(index);
                self.total += 1;
                self.free += 1;
            }
        }
    }

    /// Изъять кадр из пула навсегда (служебные структуры, нулевой кадр).
    fn reserve(&mut self, index: usize) {
        if index < self.frames && !self.is_used(index) {
            self.set_used(index);
            self.free -= 1;
        }
    }

    /// Изъять из пула участок целиком — только если **весь** он свободен.
    ///
    /// Нужен снимку паники ([`crate::crashlog`]): его участок обязан быть
    /// памятью, которую карта описала как свободную, и ни одного кадра из него
    /// не должен успеть взять кто-то ещё. Занятый кадр внутри означает одно из
    /// двух — прошивка оставила память себе, или на ней уже лежит что-то наше, —
    /// и в обоих случаях участок не берётся вовсе.
    pub fn claim_range(&mut self, start: u64, len: u64) -> bool {
        let first = (start >> PAGE_SHIFT) as usize;
        let last = (start.saturating_add(len).div_ceil(PAGE_SIZE as u64)) as usize;
        if last > self.frames || (first..last).any(|index| self.is_used(index)) {
            return false;
        }
        for index in first..last {
            self.reserve(index);
        }
        true
    }

    /// Переключить аллокатор на прямое отображение физической памяти.
    ///
    /// Вызывается один раз, сразу после `AddressSpace::activate()`: с этого
    /// момента физический адрес больше не равен виртуальному, и битовая карта (а
    /// также обнуляемые кадры) доступны по `phys + PHYS_MAP_BASE`.
    ///
    /// # Safety
    ///
    /// К моменту вызова прямое отображение обязано существовать и покрывать всю
    /// физическую память, которую описывает карта. Вызов раньше времени сделает
    /// первое же обращение к битовой карте обращением по неотображённому адресу.
    pub unsafe fn use_direct_map(&mut self) {
        self.phys_offset = PHYS_MAP_BASE;
    }

    /// Текущее смещение доступа к физической памяти.
    #[must_use]
    pub fn phys_offset(&self) -> usize {
        self.phys_offset
    }

    /// Виртуальный адрес, по которому физическая страница доступна прямо сейчас.
    ///
    /// Нужен коду подкачки: выделив кадр под таблицу страниц, в него надо что-то
    /// записать, а способ до него дотянуться зависит от того, включены ли уже
    /// таблицы ядра.
    #[must_use]
    pub fn access(&self, phys: PhysAddr) -> VirtAddr {
        VirtAddr::new((phys.as_u64() as usize).wrapping_add(self.phys_offset))
    }

    /// Выделить `count` подряд идущих обнулённых кадров, вернув адрес первого.
    ///
    /// На битовой карте это стоит того же просмотра, что и одиночное выделение,
    /// поэтому отдельная структура данных не нужна. Пригодится под DMA-буферы и
    /// под всё, что железо адресует физически непрерывно.
    pub fn allocate_contiguous(&mut self, count: usize) -> Option<PhysAddr> {
        let first = self.find_run(count)?;
        for index in first..(first + count) {
            self.set_used(index);
        }
        self.free -= count;
        self.cursor = first + count;
        let base = frame_addr(first);
        for offset in 0..count {
            self.zero_frame(frame_addr(first + offset));
        }
        Some(base)
    }

    /// Выделить `count` подряд идущих обнулённых кадров, начиная с адреса,
    /// кратного `align` кадрам.
    ///
    /// Нужно крупным страницам, и «кратно» здесь не пожелание, а требование
    /// железа: двухмегабайтная запись хранит адрес в старших битах, а младшие
    /// обязаны быть нулём. Кадр не по границе — это не «чуть хуже», это отказ
    /// страницы с разбором зарезервированного бита.
    ///
    /// Отдельно от [`Self::allocate_contiguous`] намеренно: у той есть свой
    /// потребитель (окно DMA), которому выравнивание не нужно, и менять ему
    /// поведение ради нового вызывающего значило бы чинить не то.
    ///
    /// `None` — обычный ответ, а не поломка: непрерывного выровненного куска
    /// может не быть на исправной машине с раздробленной памятью, и вызывающий
    /// обязан уметь отступить на обычные страницы.
    pub fn allocate_aligned(&mut self, count: usize, align: usize) -> Option<PhysAddr> {
        let first = self.find_run_aligned(count, align)?;
        for index in first..(first + count) {
            self.set_used(index);
        }
        self.free -= count;
        self.cursor = first + count;
        let base = frame_addr(first);
        for offset in 0..count {
            self.zero_frame(frame_addr(first + offset));
        }
        Some(base)
    }

    /// Вернуть в пул `count` подряд идущих кадров, выданных
    /// [`Self::allocate_contiguous`].
    ///
    /// # Safety
    ///
    /// Те же условия, что у [`FrameAllocator::free`], для каждого кадра
    /// диапазона.
    pub unsafe fn free_contiguous(&mut self, base: PhysAddr, count: usize) {
        for offset in 0..count {
            let addr = PhysAddr::new(base.as_u64().wrapping_add((offset * PAGE_SIZE) as u64));
            // SAFETY: условия делегированы вызывающему контрактом метода.
            unsafe { self.free(addr) };
        }
    }

    /// Найти `count` подряд идущих свободных кадров, начиная с индекса,
    /// кратного `align`.
    ///
    /// Отдельный поиск, а не фильтр поверх [`Self::find_run`], и это не
    /// дублирование: тот возвращает **первый попавшийся** пробег и по
    /// построению почти никогда не попадает на границу — курсор после каждой
    /// выдачи стоит там, где кончилась прошлая. Проверять его ответ на
    /// кратность значило бы отвергать один подходящий кусок за другим, ни разу
    /// не поискав там, где надо.
    ///
    /// Зато выравненный поиск **дешевле** обычного, а не дороже: кандидатов в
    /// начало пробега в `align` раз меньше, и пробег, наткнувшийся на занятый
    /// кадр, продолжать бессмысленно — следующая проба начинается с очередной
    /// границы, а не со следующего кадра.
    fn find_run_aligned(&self, count: usize, align: usize) -> Option<usize> {
        if count == 0 || align == 0 || count > self.free {
            return None;
        }

        // Первая граница не раньше начала карты. Курсор здесь не участвует
        // намеренно: он оптимизирует повторные мелкие выдачи, а крупные идут
        // редко и им важнее найти хоть один кусок, чем найти близкий.
        let mut start = 0usize;
        while start + count <= self.frames {
            let mut index = start;
            let end = start + count;
            let mut clean = true;
            while index < end {
                // Байт из одних единиц — восемь занятых кадров подряд.
                if index & 7 == 0 && index + 8 <= end && self.byte(index >> 3) == 0xFF {
                    // Восемь занятых сразу: следующая проба обязана начаться за
                    // ними всеми, а не за первым из них.
                    index += 7;
                    clean = false;
                    break;
                }
                if self.is_used(index) {
                    clean = false;
                    break;
                }
                index += 1;
            }
            if clean {
                return Some(start);
            }
            // Занятый кадр найден — следующая проба начинается с ближайшей
            // границы **за ним**: любая более ранняя накрыла бы тот же кадр.
            let next = index + 1;
            start = next.div_ceil(align) * align;
        }
        None
    }

    /// Найти `count` подряд идущих свободных кадров.
    fn find_run(&self, count: usize) -> Option<usize> {
        if count == 0 || count > self.free {
            return None;
        }
        // Два прохода: от курсора до конца карты, затем с самого начала. Пробег
        // через границу оборота не продолжается — кадров за концом карты нет.
        for start in [self.cursor.min(self.frames), 0] {
            let mut run = 0usize;
            let mut index = start;
            while index < self.frames {
                // Байт из одних единиц — восемь занятых кадров подряд; на
                // заполненной памяти это основной случай, и перебирать его по
                // биту незачем.
                if index & 7 == 0 && index + 8 <= self.frames && self.byte(index >> 3) == 0xFF {
                    index += 8;
                    run = 0;
                    continue;
                }
                if self.is_used(index) {
                    run = 0;
                } else {
                    run += 1;
                    if run == count {
                        return Some(index + 1 - count);
                    }
                }
                index += 1;
            }
            if start == 0 {
                break;
            }
        }
        None
    }

    /// Обнулить кадр.
    ///
    /// Контракт [`FrameAllocator`] требует выдавать кадры чистыми, и это не
    /// перестраховка: из этих кадров строятся таблицы страниц, а любой мусор в
    /// записи таблицы процессор прочтёт как валидное отображение — с битом
    /// присутствия, произвольным физическим адресом и произвольными правами.
    fn zero_frame(&self, frame: PhysAddr) {
        let ptr = self.access(frame).as_mut_ptr::<u8>();
        // SAFETY: кадр только что помечен занятым в карте, то есть больше никому
        // не принадлежит, и лежит внутри Usable-региона. `access` даёт адрес,
        // по которому физическая память видна при текущем режиме отображения.
        unsafe { ptr::write_bytes(ptr, 0, PAGE_SIZE) };
    }

    /// Адрес битовой карты в текущем режиме отображения.
    fn bitmap_ptr(&self) -> *mut u8 {
        self.access(self.bitmap).as_mut_ptr::<u8>()
    }

    fn byte(&self, index: usize) -> u8 {
        debug_assert!(index < self.bitmap_bytes);
        // SAFETY: инвариант типа — `bitmap` указывает на `bitmap_bytes` байт,
        // доступных по `bitmap + phys_offset`; индекс внутри этого диапазона,
        // потому что все вызывающие получают его из номера кадра `< frames`, а
        // `bitmap_bytes == frames.div_ceil(8)`.
        unsafe { ptr::read(self.bitmap_ptr().add(index)) }
    }

    fn set_byte(&mut self, index: usize, value: u8) {
        debug_assert!(index < self.bitmap_bytes);
        // SAFETY: см. `byte`.
        unsafe { ptr::write(self.bitmap_ptr().add(index), value) };
    }

    fn is_used(&self, index: usize) -> bool {
        self.byte(index >> 3) & (1 << (index & 7)) != 0
    }

    fn set_used(&mut self, index: usize) {
        let byte = index >> 3;
        self.set_byte(byte, self.byte(byte) | (1 << (index & 7)));
    }

    fn set_free(&mut self, index: usize) {
        let byte = index >> 3;
        self.set_byte(byte, self.byte(byte) & !(1 << (index & 7)));
    }
}

impl BitmapFrameAllocator {
    /// [`FrameAllocator::allocate`] without zeroing - for [`take_zeroed`],
    /// which zeroes outside the pool lock. The caller must zero the frame
    /// before anybody sees it.
    fn allocate_unzeroed(&mut self) -> Option<PhysAddr> {
        let index = self.find_run(1)?;
        self.set_used(index);
        self.free -= 1;
        self.cursor = index + 1;
        Some(frame_addr(index))
    }
}

impl FrameAllocator for BitmapFrameAllocator {
    fn allocate(&mut self) -> Option<PhysAddr> {
        let index = self.find_run(1)?;
        self.set_used(index);
        self.free -= 1;
        self.cursor = index + 1;
        let frame = frame_addr(index);
        self.zero_frame(frame);
        Some(frame)
    }

    unsafe fn free(&mut self, frame: PhysAddr) {
        if !frame.is_page_aligned() {
            kprintln!("mm: refusing to free unaligned frame {:?}", frame);
            return;
        }
        let index = (frame.as_u64() >> PAGE_SHIFT) as usize;
        if index >= self.frames {
            kprintln!("mm: refusing to free frame {:?} outside the bitmap", frame);
            return;
        }
        // Освобождение служебной памяти — не «двойное освобождение», а нечто
        // худшее: битовая карта живёт в этих кадрах, и выдав их наружу,
        // аллокатор затрёт сам себя.
        if index.wrapping_sub(self.bitmap_first_frame) < self.bitmap_frames {
            kprintln!("mm: refusing to free frame {:?} holding the frame bitmap", frame);
            return;
        }
        if !self.is_used(index) {
            kprintln!("mm: double free of frame {:?}, ignored", frame);
            return;
        }
        // Разделённый кадр (фаза 71g): уходит один владелец, кадр остаётся
        // остальным.
        if let Some(table) = self.shares.filter(|_| index < self.usable_frames) {
            let slot = self.share_slot(table, index);
            // SAFETY: см. `share`.
            unsafe {
                if *slot > 0 {
                    *slot -= 1;
                    return;
                }
            }
        }
        self.set_free(index);
        self.free += 1;
        // Курсор отводится назад: освобождённый кадр горячий в кеше, и следующее
        // выделение разумнее начать искать именно с него.
        self.cursor = self.cursor.min(index);
    }

    fn stats(&self) -> FrameStats {
        FrameStats { total: self.total, free: self.free }
    }
}

/// Физический адрес кадра по его номеру.
fn frame_addr(index: usize) -> PhysAddr {
    PhysAddr::new((index as u64) << PAGE_SHIFT)
}

/// Округление вверх до кратного `align` (степень двойки) без переполнения.
fn align_up_u64(value: u64, align: u64) -> u64 {
    match value.checked_add(align - 1) {
        Some(sum) => sum & !(align - 1),
        // Значение у самого потолка u64 — карта заведомо повреждена. Вернуть
        // невыровненный максимум безопасно: любой диапазон, начинающийся здесь,
        // отсечётся проверкой `first >= last` у вызывающего.
        None => value,
    }
}

/// Глобальный аллокатор кадров. `None`, пока не вызван [`init`].
static FRAMES: SpinLock<Option<BitmapFrameAllocator>> = SpinLock::new(None);

/// Поднять глобальный аллокатор кадров по карте памяти загрузчика.
///
/// Возвращает состояние пула сразу после инициализации — удобно напечатать.
///
/// # Safety
///
/// Требования [`BitmapFrameAllocator::new`]: проверенный `info`, действующее
/// identity-отображение, ровно один вызов за время жизни ядра.
pub unsafe fn init(info: &BootInfo) -> Result<FrameStats, FrameInitError> {
    // SAFETY: см. контракт функции.
    let allocator = unsafe { BitmapFrameAllocator::new(info) }?;
    let stats = allocator.stats();
    *FRAMES.lock() = Some(allocator);
    Ok(stats)
}

/// Выполнить операцию над глобальным аллокатором кадров.
///
/// Возвращает `None`, если [`init`] ещё не вызывался. Паникует при попытке
/// войти повторно из вложенного вызова: выдать второй `&mut` на то же состояние
/// нельзя, а тихо вернуть `None` — значит превратить ошибку в загадочную
/// нехватку памяти где-то дальше.
/// `#[track_caller]` (G2): the interrupts-off record of `perf-diag` names
/// the caller, not this line.
#[track_caller]
pub fn with<R>(f: impl FnOnce(&mut BitmapFrameAllocator) -> R) -> Option<R> {
    // `try_lock`, а не `lock`, и это не оптимизация. Лок, который держит этот же
    // процессор, означает ровно одно: мы уже внутри `with` и пришли сюда из `f`.
    // Обычный `lock` в этом случае стал бы ждать сам себя — не паника, а вечное
    // молчание. Лок соседнего процессора `try_lock` дожидается, как и должен:
    // с фазы 43 сам лок помнит номер процессора, который его держит, и отличает
    // рекурсию от конкуренции (то, что стояло здесь пометкой `TODO(SMP)`).
    let Some(mut frames) = FRAMES.try_lock() else {
        panic!("mm::frame::with is not re-entrant");
    };
    // `f` вправе печатать: вывод берёт свои локи (serial, консоль) и никогда не
    // просит кадров, поэтому цикла ожидания через диагностику здесь не выходит.
    frames.as_mut().map(f)
}

/// Состояние пула кадров. Нули, если аллокатор ещё не поднят.
#[must_use]
pub fn stats() -> FrameStats {
    // Frames waiting zeroed in the per-CPU caches are free for every
    // purpose but the bitmap (G2): counting them as used would make the
    // leak checks (`frames N of M used` before and after) drift.
    with(|allocator| allocator.stats())
        .map(|mut stats| {
            stats.free += CACHED.load(core::sync::atomic::Ordering::Relaxed);
            stats
        })
        .unwrap_or_default()
}

/// Забрать кадр ниже 640 КиБ, отложенный под код запуска остальных процессоров.
///
/// `None` — такого кадра не нашлось при запуске или его уже забрали: отдаётся он
/// один раз.
pub fn take_low_frame() -> Option<PhysAddr> {
    with(BitmapFrameAllocator::take_low_frame).flatten()
}

/// Забрать второй кадр ниже 640 КиБ — под корень таблиц запуска процессоров.
pub fn take_low_root() -> Option<PhysAddr> {
    with(BitmapFrameAllocator::take_low_root).flatten()
}

/// Перевести глобальный аллокатор на прямое отображение физической памяти.
///
/// # Safety
///
/// Условия [`BitmapFrameAllocator::use_direct_map`]: прямое отображение уже
/// построено и активно.
pub unsafe fn use_direct_map() {
    // SAFETY: условие делегировано вызывающему.
    let switched = with(|allocator| unsafe { allocator.use_direct_map() });
    if switched.is_none() {
        kprintln!("mm: frame allocator is not initialised, direct map switch ignored");
    }
}

// ---- Per-CPU caches of zeroed frames (G2, 21.11.2026) ----------------------
//
// Every page fault of a program took the global pool lock (interrupts off)
// and zeroed its 4 KiB *inside* it; anonymous fault-around did that up to
// eight times per fault. On D2R (16 threads) 40-90 k faults per 30 s at
// ~21 us each queued on that one lock. Now each CPU keeps a small stack of
// frames that are already zeroed: a fault takes one under a per-CPU lock;
// an empty stack is refilled in one pool-lock round of [`REFILL`] frames
// zeroed *outside* the lock, and idle CPUs top their stacks up in advance
// ([`refill_idle`]). The frames in the stacks count as used in
// [`stats`] (at most [`MAGAZINE`] per CPU, 4 MiB on 16 CPUs).

/// Frames a CPU keeps zeroed.
const MAGAZINE: usize = 64;
/// Frames taken from the pool per refill.
const REFILL: usize = 32;
/// Idle CPUs refill only while the pool has more than this many frames.
const IDLE_FLOOR: usize = 16 * 1024;

struct Magazine {
    frames: [u64; MAGAZINE],
    len: usize,
    /// A fault took a frame since the last idle refill.
    used: bool,
}

static MAGAZINES: [SpinLock<Magazine>; crate::smp::MAX_CPUS] =
    [const { SpinLock::new(Magazine { frames: [0; MAGAZINE], len: 0, used: false }) }; crate::smp::MAX_CPUS];

/// Frames sitting in all caches now.
static CACHED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// Frames handed out from the caches and refills (`perf-diag`).
pub static ZEROED_HITS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub static ZEROED_REFILLS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Take up to `want` frames from the pool while it keeps more than
/// `reserve` free, zero them outside the lock. Returns how many.
fn take_batch(out: &mut [PhysAddr], reserve: usize) -> usize {
    let taken = with(|frames| {
        let mut n = 0;
        while n < out.len() && frames.free > reserve {
            match frames.allocate_unzeroed() {
                Some(frame) => {
                    out[n] = frame;
                    n += 1;
                }
                None => break,
            }
        }
        (n, frames.phys_offset())
    });
    let Some((n, offset)) = taken else { return 0 };
    for frame in &out[..n] {
        // SAFETY: the frames were just marked used and belong to us alone;
        // the direct map shows physical memory at `offset`.
        unsafe { core::ptr::write_bytes((frame.as_u64() as usize + offset) as *mut u8, 0, PAGE_SIZE as usize) };
    }
    ZEROED_REFILLS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    n
}

/// A zeroed frame, cheaply: from this CPU's cache, refilled in batches.
/// `None` - the pool has `reserve` frames or fewer left (the same rule as
/// a direct allocation with that reserve).
pub fn take_zeroed(reserve: usize) -> Option<PhysAddr> {
    {
        let mut magazine = MAGAZINES[crate::smp::cpu()].lock();
        if magazine.len > 0 {
            magazine.len -= 1;
            magazine.used = true;
            CACHED.fetch_sub(1, core::sync::atomic::Ordering::Relaxed);
            let frame = magazine.frames[magazine.len];
            ZEROED_HITS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            return Some(PhysAddr::new(frame));
        }
    }
    let mut batch = [PhysAddr::new(0); REFILL];
    let n = take_batch(&mut batch, reserve);
    if n == 0 {
        return None;
    }
    let mut left = &batch[1..n];
    {
        let mut magazine = MAGAZINES[crate::smp::cpu()].lock();
        magazine.used = true;
        while let Some((&frame, rest)) = left.split_first() {
            if magazine.len == MAGAZINE {
                break;
            }
            let at = magazine.len;
            magazine.frames[at] = frame.as_u64();
            magazine.len += 1;
            CACHED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            left = rest;
        }
    }
    if !left.is_empty() {
        with(|frames| {
            for &frame in left {
                // SAFETY: taken above and never shown to anybody.
                unsafe { frames.free(frame) };
            }
        });
    }
    Some(batch[0])
}

/// Give back a frame from [`take_zeroed`] that nobody wrote to (a fault
/// that turned out not to need it): into the cache, or to the pool.
pub fn put_zeroed(frame: PhysAddr) {
    {
        let mut magazine = MAGAZINES[crate::smp::cpu()].lock();
        if magazine.len < MAGAZINE {
            let at = magazine.len;
            magazine.frames[at] = frame.as_u64();
            magazine.len += 1;
            CACHED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            return;
        }
    }
    with(|frames| {
        // SAFETY: the caller owns the frame and has not mapped it anywhere.
        unsafe { frames.free(frame) };
    });
}

/// From the idle loop: top this CPU's cache up if faults used it, so the
/// next burst of faults finds zeroed frames (zeroing costs idle time, not
/// fault time).
pub fn refill_idle() {
    let cpu = crate::smp::cpu();
    let need = {
        let Some(magazine) = MAGAZINES.get(cpu).map(SpinLock::lock) else { return };
        if !magazine.used || magazine.len >= MAGAZINE / 2 {
            return;
        }
        MAGAZINE - magazine.len
    };
    let mut batch = [PhysAddr::new(0); MAGAZINE];
    let n = take_batch(&mut batch[..need.min(MAGAZINE)], IDLE_FLOOR);
    if n == 0 {
        return;
    }
    let mut left = &batch[..n];
    {
        let mut magazine = MAGAZINES[cpu].lock();
        magazine.used = false;
        while let Some((&frame, rest)) = left.split_first() {
            if magazine.len == MAGAZINE {
                break;
            }
            let at = magazine.len;
            magazine.frames[at] = frame.as_u64();
            magazine.len += 1;
            CACHED.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            left = rest;
        }
    }
    if !left.is_empty() {
        with(|frames| {
            for &frame in left {
                // SAFETY: taken above and never shown to anybody.
                unsafe { frames.free(frame) };
            }
        });
    }
}

/// `count` contiguous zeroed frames, zeroed *outside* the pool lock (G2):
/// a 14 MiB GPU buffer zeroed under it kept interrupts off for ~10 ms
/// (`irq-off worst ... frame.rs` in perf-diag) - a deaf CPU for TLB
/// shootdowns and the timer. `None` - no run, or the pool would keep
/// `reserve` frames or fewer.
pub fn take_contiguous_zeroed(count: usize, reserve: usize) -> Option<PhysAddr> {
    let (first, offset) = with(|frames| {
        if count == 0 || frames.free <= reserve + count {
            return None;
        }
        let first = frames.find_run(count)?;
        for index in first..first + count {
            frames.set_used(index);
        }
        frames.free -= count;
        frames.cursor = first + count;
        Some((frame_addr(first), frames.phys_offset()))
    })
    .flatten()?;
    // SAFETY: the run was just marked used and belongs to the caller alone;
    // the direct map shows physical memory at `offset`.
    unsafe { core::ptr::write_bytes((first.as_u64() as usize + offset) as *mut u8, 0, count * PAGE_SIZE as usize) };
    Some(first)
}
