// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! Драйвер — программа: ядро отдаёт ей устройство PCI (веха «драйверы по
//! VID:PID», часть Д1).
//!
//! # Зачем программа, а не модуль ядра
//!
//! Упавшая программа снимается, как любая программа; упавший модуль ронял бы
//! машину. Договор с программой — системные вызовы (`docs/ABI.md`), договор с
//! модулем был бы внутренностями ядра. Цена — четыре вызова:
//! [`user_abi::SYS_DEVICE_OPEN`], [`user_abi::SYS_DEVICE_MAP`],
//! [`user_abi::SYS_DEVICE_WAIT`], [`user_abi::SYS_DMA_ALLOC`].
//!
//! # Чего это не защищает, и это надо знать
//!
//! IOMMU ядро не настраивает. Устройство, которому дали управление шиной,
//! пишет по любому физическому адресу, какой ему сообщат, — то есть программа
//! с правом `devices` равна ядру по силе. Поэтому право выдаётся только
//! подписанному пакету (часть Д2), а здесь проверяется лишь его наличие.
//!
//! # Прерывания: места, а не векторы
//!
//! Векторы MSI ядро выдаёт навсегда — освобождать их оно не умеет, и учить его
//! незачем. Драйверов-программ немного, поэтому у каждого из [`SLOTS`] мест
//! свой вектор, выделенный при первом использовании и оставшийся за местом.
//! Программа, занявшая место, получает его вектор; следующая — тот же. Иначе
//! драйвер, запущенный десять раз, унёс бы десять векторов из восьми.
//!
//! # Линия INTx (03.12)
//!
//! Устройству без MSI (или программе, попросившей линию флагом
//! [`user_abi::DEVICE_OPEN_INTX`]) место подписывается на его линию INTx —
//! разделяемую, уровневую. Снять признак у устройства ядро не умеет (регистров
//! драйвера оно не знает), поэтому делает то же, что `uio_pci_generic` у Linux:
//! обработчик смотрит бит `Interrupt Status` в регистре `Status` (PCI 2.3), и
//! если поднял линию этот драйвер — ставит устройству `Interrupt Disable`, то
//! есть гасит линию со стороны устройства, отмечает место и будит программу.
//! Программа разбирается со своим устройством и снова зовёт ожидание — оно и
//! снимает `Interrupt Disable`. Не своё (бит не стоит) обработчик не трогает:
//! на линии сидят и другие.
//!
//! Обработчик однажды подписанного места на линии остаётся навсегда (линии,
//! как и векторы, ядро не освобождает); когда места никто не занимает, он
//! ничего не делает.
//!
//! # Уход
//!
//! Всё, что программа взяла, отдаётся в [`Program::release_devices`] — на пути
//! выхода, в том числе снятой за отказ, **до** разбора пространства. Порядок
//! там не случаен: сначала устройству выключается управление шиной и MSI,
//! потом снимаются отображения, и только потом память для DMA возвращается в
//! окно ядра. Наоборот — и устройство успело бы записать в память, отданную
//! уже другому.

use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use alloc::vec::Vec;

use user_abi::{MAX_DEVICES, MAX_DMA_BYTES};

use super::{MmapError, Mapping, Program, Source};
use crate::mm::{PAGE_SIZE, PageFlags, VirtAddr};
use crate::{irq, kprintln, pci, sched};

/// Сколько драйверов-программ может работать одновременно.
pub const SLOTS: usize = 4;

/// Кто занимает место: номер задачи плюс один; ноль — свободно.
static SLOT_OWNER: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];
/// Адрес и данные MSI места — ноль, пока вектор ещё не выделен.
static SLOT_MSI_ADDRESS: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static SLOT_MSI_DATA: [AtomicU32; SLOTS] = [const { AtomicU32::new(0) }; SLOTS];
/// Сколько прерываний пришло с прошлого вопроса программы.
static SLOT_PENDING: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];

/// Обработчики мест: у прерывания нет аргумента, а место знать надо.
static TRAMPOLINES: [fn(); SLOTS] = [|| fire(0), || fire(1), || fire(2), || fire(3)];

/// Устройство места, которое прерывает линией INTx, — для обработчика линии.
static SLOT_LINE_DEVICE: [crate::sync::SpinLock<Option<pci::Device>>; SLOTS] =
    [const { crate::sync::SpinLock::new(None) }; SLOTS];

/// Обработчики линий мест (см. «Линия INTx» в заголовке модуля).
static LINE_TRAMPOLINES: [fn(); SLOTS] = [|| line_fire(0), || line_fire(1), || line_fire(2), || line_fire(3)];

/// `Status`, бит 3: функция поднимает свою линию INTx (PCI 2.3).
const STATUS_INTERRUPT: u32 = 1 << (16 + 3);
/// `Command`, бит 10: функции запрещено поднимать линию.
const COMMAND_INTX_DISABLE: u32 = 1 << 10;

/// Линия, на которой сидит место, сработала: своё ли это.
fn line_fire(slot: usize) {
    let mine = {
        let device = SLOT_LINE_DEVICE[slot].lock();
        match device.as_ref() {
            Some(device) => {
                let word = device.config32(0x04);
                if word & STATUS_INTERRUPT != 0 && word & COMMAND_INTX_DISABLE == 0 {
                    // Только `Command` (младшая половина): в `Status` биты
                    // ошибок снимаются записью единицы, и записать прочитанное
                    // обратно значило бы их стереть. Нули там ничего не делают.
                    // SAFETY: устройство принадлежит программе места; бит
                    // `Interrupt Disable` гасит линию со стороны устройства.
                    unsafe { device.write_config32(0x04, (word & 0xFFFF) | COMMAND_INTX_DISABLE) };
                    true
                } else {
                    false
                }
            }
            None => false,
        }
    };
    if mine {
        fire(slot);
    }
}

/// The doorbell of a place: wake the program that sleeps in `SYS_DEVICE_WAIT`
/// as an interrupt of its device would (the kernel puts a frame into the
/// program's network ring, `net::ldhost`).
pub(crate) fn kick(slot: usize) {
    if slot < SLOTS {
        fire(slot);
    }
}

/// Прерывание места `slot`: отметить и разбудить. Снимать признак у
/// устройства — дело драйвера: ядро не знает его регистров. У MSI это и не
/// нужно — сообщение не уровень, и повторяться само оно не будет.
fn fire(slot: usize) {
    SLOT_PENDING[slot].fetch_add(1, Ordering::AcqRel);
    sched::wake_irq(source(slot));
}

/// Источник прерывания места — для планировщика и для команды `irq`.
const fn source(slot: usize) -> u32 {
    irq::source::DRIVER_FIRST + slot as u32
}

/// Устройство, взятое программой.
pub struct Held {
    device: pci::Device,
    slot: usize,
    msi_on: bool,
    /// Прерывает линией INTx (см. заголовок модуля), а не MSI.
    intx: bool,
    /// The I/O BARs of the device - first port and length (13.12,
    /// `SYS_DEVICE_PORT`), sized once when the program took the device.
    io: [Option<(u16, u32)>; 6],
    /// I/O decoding was turned on for the program.
    io_on: bool,
}

/// Почему не вышло.
#[derive(Debug, Clone, Copy)]
pub enum DriverError {
    NotFound,
    Taken,
    Limit,
    NoInterrupts,
    BadHandle,
    NoMemory,
    /// The arguments do not fit the call (width, offset, a wrong ring).
    Invalid,
    /// The kernel keeps this for itself (a BAR, the expansion ROM).
    Refused,
}

impl Program {
    /// Взять устройство `vendor:device` (которое `index`-е по счёту; флаги
    /// `user_abi::DEVICE_OPEN_*` — в старших битах `index`).
    pub fn open_device(&mut self, vendor: u16, device: u16, index: usize) -> Result<usize, DriverError> {
        let want_line = index & user_abi::DEVICE_OPEN_INTX != 0;
        let index = index & user_abi::DEVICE_OPEN_INDEX_MASK;
        let handle = self.devices.iter().position(Option::is_none).ok_or(DriverError::Limit)?;

        let rsdp = crate::acpi::rsdp();
        // SAFETY: ядро давно на своих таблицах; `discover` читает таблицы
        // прошивки или мост из дерева — то же, что делает перепись устройств.
        let root = unsafe { pci::Root::discover(rsdp) }.map_err(|_| DriverError::NotFound)?;
        let mut seen = 0usize;
        let mut found = None;
        // SAFETY: см. выше.
        unsafe {
            pci::for_each(&root, |candidate| {
                if candidate.vendor == vendor && candidate.device == device {
                    if seen == index {
                        found = Some(*candidate);
                        return false;
                    }
                    seen += 1;
                }
                true
            });
        }
        let found = found.ok_or(DriverError::NotFound)?;
        if crate::devices::claimed_by(found.address).is_some() {
            return Err(DriverError::Taken);
        }

        let owner = sched::current().as_u32() + 1;
        let slot = SLOT_OWNER
            .iter()
            .position(|taken| taken.compare_exchange(0, owner, Ordering::AcqRel, Ordering::Acquire).is_ok())
            .ok_or(DriverError::Limit)?;
        SLOT_PENDING[slot].store(0, Ordering::Release);
        crate::devices::claim(found.address, "a driver program");

        // Карта, вставленная после загрузки, приходит без адресов: прошивка её
        // не видела (03.12, горячее подключение). Адрес ей даётся в окне моста
        // над ней — до того, как ей разрешат отвечать на память.
        if found.memory_bar(0).is_none() {
            // SAFETY: устройство только что занято этой программой и ещё не
            // включено; его соседей по шине замер не трогает, если они заняты.
            match unsafe { pci::place_unset_bars(&root, &found) } {
                Ok(_) => {}
                Err(why) => kprintln!("  driver      : {} has no address and none could be given: {why}", found.address),
            }
        }

        // SAFETY: устройство теперь наше; кольца и буферы программа построит
        // сама, а до того, как она сообщит их адреса, устройство не знает, куда
        // писать, — как и любое устройство сразу после включения.
        unsafe { found.enable_bus_master() };
        kprintln!(
            "  driver      : {} {:04x}:{:04x} given to {} (place {slot})",
            found.address,
            vendor,
            device,
            sched::current()
        );
        // The I/O BARs are sized now, before the program touches the device
        // (sizing turns decoding off for a moment).
        let io = core::array::from_fn(|bar| found.io_bar(bar));
        self.devices[handle] = Some(Held { device: found, slot, msi_on: false, intx: false, io, io_on: false });

        // Линия INTx (03.12): у устройства нет MSI, или программа попросила
        // линию сама. Обработчик места встаёт на линию до того, как устройству
        // разрешат её поднимать (это делает `request`).
        if want_line || found.msi().is_none() {
            *SLOT_LINE_DEVICE[slot].lock() = Some(found);
            match irq::routing::request(&found, LINE_TRAMPOLINES[slot]) {
                Some(gsi) => {
                    if let Some(held) = self.devices[handle].as_mut() {
                        held.intx = true;
                    }
                    kprintln!("  driver      : INTx -> GSI {gsi}, interrupts arrive at place {slot}");
                    return Ok(handle);
                }
                None => {
                    *SLOT_LINE_DEVICE[slot].lock() = None;
                    if found.msi().is_none() {
                        kprintln!("  driver      : no MSI and no routed INTx line for this device");
                        return Ok(handle);
                    }
                    kprintln!("  driver      : the INTx line asked for is not routed; MSI instead");
                }
            }
        }
        // MSI — сразу, а не при первом ожидании. Первая версия включала его в
        // `SYS_DEVICE_WAIT`, и карта `edu` успевала досчитать раньше: её
        // прерывание уходило по линии INTx, которой никто не слушал, и
        // программа ждала вечно. Пришедшее раньше вопроса копится в счётчике
        // места. Устройство без MSI это не останавливает — ответ «прерываний
        // нет» даст ожидание.
        match self.arm_device(handle) {
            Ok(slot) => kprintln!(
                "  driver      : MSI -> {:#x} data {:#x}, interrupts arrive at place {slot}",
                SLOT_MSI_ADDRESS[slot].load(Ordering::Acquire),
                SLOT_MSI_DATA[slot].load(Ordering::Acquire)
            ),
            Err(err) => kprintln!("  driver      : no interrupts for this device ({err:?})"),
        }
        Ok(handle)
    }

    /// Read or write the PCI configuration space of the held device `handle`
    /// (`SYS_DEVICE_CONFIG`, see the contract in `user_abi`).
    pub fn device_config(&self, handle: usize, arg: usize, value: u32) -> Result<u32, DriverError> {
        let held = self.devices.get(handle).and_then(Option::as_ref).ok_or(DriverError::BadHandle)?;
        let offset = arg & 0xFFFF;
        let width = (arg >> user_abi::DEVICE_CONFIG_WIDTH_SHIFT) & 0xFF;
        if !matches!(width, 1 | 2 | 4) || offset % width != 0 || offset + width > 256 {
            return Err(DriverError::Invalid);
        }
        let aligned = offset & !3;
        let shift = (offset & 3) * 8;
        let mask: u32 = if width == 4 { u32::MAX } else { (1u32 << (width * 8)) - 1 };
        let word = held.device.config32(aligned);
        if arg & user_abi::DEVICE_CONFIG_WRITE == 0 {
            return Ok((word >> shift) & mask);
        }
        // The windows were given out by the kernel and stay where they are.
        let end = offset + width;
        if (offset < 0x28 && end > 0x10) || (offset < 0x34 && end > 0x30) {
            return Err(DriverError::Refused);
        }
        let mut next = (word & !(mask << shift)) | ((value & mask) << shift);
        if aligned == 0x04 {
            // `Status` (the upper half) clears by writing ones: only the bits
            // the program aimed at it go out, never the ones read back.
            let status = ((value & mask) << shift) & 0xFFFF_0000;
            next = (next & 0xFFFF) | status;
        }
        // SAFETY: the device is the program's own (held); `Command` is the
        // register a driver owns, the BARs and the ROM were refused above.
        unsafe { held.device.write_config32(aligned, next) };
        Ok(value & mask)
    }

    /// Port I/O of the held device `handle` (`SYS_DEVICE_PORT`, 13.12): only
    /// inside one of its I/O BARs.
    pub fn device_port(&mut self, handle: usize, arg: usize, value: u32) -> Result<u32, DriverError> {
        let held = self.devices.get_mut(handle).and_then(Option::as_mut).ok_or(DriverError::BadHandle)?;
        let port = arg & 0xFFFF;
        let width = (arg >> user_abi::DEVICE_PORT_WIDTH_SHIFT) & 0xFF;
        if !matches!(width, 1 | 2 | 4) || port % width != 0 {
            return Err(DriverError::Invalid);
        }
        let inside = held.io.iter().flatten().any(|&(base, len)| {
            let (base, len) = (usize::from(base), len as usize);
            port >= base && port + width <= base + len
        });
        if !inside {
            return Err(DriverError::Refused);
        }
        #[cfg(target_arch = "x86_64")]
        {
            if !held.io_on {
                // SAFETY: the device is the program's own; the BAR was given
                // out by the firmware or the kernel.
                unsafe { held.device.enable_io_space() };
                held.io_on = true;
            }
            // SAFETY: the port lies inside an I/O BAR of the device the
            // program holds (checked above), the width is 1, 2 or 4.
            if arg & user_abi::DEVICE_PORT_WRITE != 0 {
                unsafe { crate::arch::port_write(port as u16, width, value) };
                Ok(value)
            } else {
                Ok(unsafe { crate::arch::port_read(port as u16, width) })
            }
        }
        #[cfg(not(target_arch = "x86_64"))]
        {
            let _ = value;
            Err(DriverError::Invalid)
        }
    }

    /// Make the held device `handle` a network interface of the system: the
    /// ring is the buffer whose physical address is `ring_phys`
    /// (`SYS_NETDEV`).
    pub fn netdev_register(&mut self, handle: usize, ring_phys: u64) -> Result<&'static str, DriverError> {
        use user_abi::{
            NETDEV_DRIVER_E1000, NETDEV_DRIVER_E1000E, NETDEV_DRIVER_IGB, NETDEV_DRIVER_IGC, NETDEV_DRIVER_NAMED,
            NETDEV_DRIVER_R8169, NETDEV_DRIVER_RUST, NETRING_BYTES, NETRING_DRIVER_AT, NETRING_MAC_AT, NETRING_MAGIC, NETRING_MAGIC_AT,
            NETRING_NAME_AT, NETRING_NAME_BYTES,
        };
        let held = self.devices.get(handle).and_then(Option::as_ref).ok_or(DriverError::BadHandle)?;
        let (slot, address) = (held.slot, held.device.address);
        let buffer = self.dma.iter().find(|buffer| buffer.phys().as_u64() == ring_phys).ok_or(DriverError::NotFound)?;
        if buffer.len() < NETRING_BYTES {
            return Err(DriverError::Invalid);
        }
        let base = buffer.virt().as_usize();
        // SAFETY: the buffer is the caller's own, mapped for the kernel, and
        // at least `NETRING_BYTES` long (checked above).
        let (magic, driver, mac) = unsafe {
            let mut mac = [0u8; 6];
            for (at, byte) in mac.iter_mut().enumerate() {
                *byte = ((base + NETRING_MAC_AT + at) as *const u8).read_volatile();
            }
            (
                ((base + NETRING_MAGIC_AT) as *const u32).read_volatile(),
                ((base + NETRING_DRIVER_AT) as *const u32).read_volatile(),
                mac,
            )
        };
        if magic != NETRING_MAGIC || mac == [0; 6] || mac[0] & 1 != 0 {
            return Err(DriverError::Invalid);
        }
        let name = match driver {
            NETDEV_DRIVER_E1000 => "e1000 (linux)",
            NETDEV_DRIVER_E1000E => "e1000e (linux)",
            NETDEV_DRIVER_IGB => "igb (linux)",
            NETDEV_DRIVER_IGC => "igc (linux)",
            NETDEV_DRIVER_R8169 => "r8169 (linux)",
            NETDEV_DRIVER_NAMED | NETDEV_DRIVER_RUST => {
                // SAFETY: the header is inside the buffer checked above.
                let raw: [u8; NETRING_NAME_BYTES] = unsafe {
                    core::array::from_fn(|at| ((base + NETRING_NAME_AT + at) as *const u8).read_volatile())
                };
                let len = raw.iter().position(|&byte| byte == 0).ok_or(DriverError::Invalid)?;
                let name = &raw[..len];
                if name.is_empty()
                    || !name.iter().all(|&byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
                {
                    return Err(DriverError::Invalid);
                }
                let name = core::str::from_utf8(name).map_err(|_| DriverError::Invalid)?;
                hosted_name(name, if driver == NETDEV_DRIVER_RUST { "rust" } else { "linux" })
            }
            _ => return Err(DriverError::Invalid),
        };
        if !crate::net::ldhost::attach(base, slot, mac, name) {
            return Err(DriverError::Taken);
        }
        crate::devices::reclaim(address, name);
        Ok(name)
    }

    /// Make the held device `handle` the machine's Wi-Fi adapter through the
    /// ring `LDW1` at `ring_phys` (`SYS_NETDEV`, `NETDEV_WIFI_REGISTER`,
    /// 13.12; see `wifi::ldhost`). A new adapter comes back for
    /// `wifi::pc::register`, which the caller does without this lock.
    pub fn netdev_wifi_register(
        &mut self,
        handle: usize,
        ring_phys: u64,
    ) -> Result<(&'static str, Option<alloc::boxed::Box<dyn wifi::radio::Radio>>), DriverError> {
        use user_abi::{
            WIFIRING_BYTES, WIFIRING_DRIVER_AT, WIFIRING_MAC_AT, WIFIRING_MAGIC, WIFIRING_MAGIC_AT, WIFIRING_PRODUCT_AT,
            WIFIRING_PRODUCT_BYTES,
        };
        let held = self.devices.get(handle).and_then(Option::as_ref).ok_or(DriverError::BadHandle)?;
        let (slot, address) = (held.slot, held.device.address);
        let buffer = self.dma.iter().find(|buffer| buffer.phys().as_u64() == ring_phys).ok_or(DriverError::NotFound)?;
        if buffer.len() < WIFIRING_BYTES {
            return Err(DriverError::Invalid);
        }
        let base = buffer.virt().as_usize();
        // SAFETY: the buffer is the caller's own, mapped for the kernel, and
        // at least `WIFIRING_BYTES` long (checked above).
        let (magic, driver, mac, product) = unsafe {
            let mut mac = [0u8; 6];
            for (at, byte) in mac.iter_mut().enumerate() {
                *byte = ((base + WIFIRING_MAC_AT + at) as *const u8).read_volatile();
            }
            let mut product = [0u8; WIFIRING_PRODUCT_BYTES];
            for (at, byte) in product.iter_mut().enumerate() {
                *byte = ((base + WIFIRING_PRODUCT_AT + at) as *const u8).read_volatile();
            }
            (
                ((base + WIFIRING_MAGIC_AT) as *const u32).read_volatile(),
                ((base + WIFIRING_DRIVER_AT) as *const u32).read_volatile(),
                mac,
                product,
            )
        };
        if magic != WIFIRING_MAGIC || mac == [0; 6] || mac[0] & 1 != 0 {
            return Err(DriverError::Invalid);
        }
        let name = crate::wifi::ldhost::driver_name(driver).ok_or(DriverError::Invalid)?;
        let end = product.iter().position(|byte| *byte == 0).unwrap_or(product.len());
        let product = alloc::string::String::from(alloc::string::String::from_utf8_lossy(&product[..end]).trim());
        let product = if product.is_empty() { alloc::format!("Беспроводной адаптер ({name})") } else { product };
        let radio = crate::wifi::ldhost::attach(base, slot, name, mac, product).map_err(|_| DriverError::Taken)?;
        crate::devices::reclaim(address, name);
        Ok((name, radio))
    }

    /// Make the held device `handle` a card reader of the system through the
    /// block ring `LDB1` at `ring_phys` (`SYS_NETDEV`, `NETDEV_BLOCK_REGISTER`,
    /// 22.12; see `block::ldhost`).
    pub fn netdev_block_register(&mut self, handle: usize, ring_phys: u64) -> Result<&'static str, DriverError> {
        use user_abi::{BLKRING_BYTES, BLKRING_MAGIC, BLKRING_MAGIC_AT, BLKRING_NAME_AT, BLKRING_NAME_BYTES};
        let held = self.devices.get(handle).and_then(Option::as_ref).ok_or(DriverError::BadHandle)?;
        let (slot, address) = (held.slot, held.device.address);
        let buffer = self.dma.iter().find(|buffer| buffer.phys().as_u64() == ring_phys).ok_or(DriverError::NotFound)?;
        if buffer.len() < BLKRING_BYTES {
            return Err(DriverError::Invalid);
        }
        let base = buffer.virt().as_usize();
        // SAFETY: the buffer is the caller's own, mapped for the kernel, and
        // at least `BLKRING_BYTES` long (checked above).
        let (magic, raw) = unsafe {
            (
                ((base + BLKRING_MAGIC_AT) as *const u32).read_volatile(),
                core::array::from_fn::<u8, BLKRING_NAME_BYTES, _>(|at| ((base + BLKRING_NAME_AT + at) as *const u8).read_volatile()),
            )
        };
        if magic != BLKRING_MAGIC {
            return Err(DriverError::Invalid);
        }
        let len = raw.iter().position(|&byte| byte == 0).ok_or(DriverError::Invalid)?;
        let name = &raw[..len];
        if name.is_empty() || !name.iter().all(|&byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-') {
            return Err(DriverError::Invalid);
        }
        let name = hosted_name(core::str::from_utf8(name).map_err(|_| DriverError::Invalid)?, "linux");
        if !crate::block::ldhost::attach(base, slot, name) {
            return Err(DriverError::Taken);
        }
        crate::devices::reclaim(address, name);
        Ok(name)
    }

    /// The place of the held device `handle` (for `NETDEV_UNREGISTER`).
    pub fn netdev_slot(&self, handle: usize) -> Option<usize> {
        self.devices.get(handle).and_then(Option::as_ref).map(|held| held.slot)
    }

    /// Отобразить BAR `bar` устройства `handle`; вернуть адрес.
    pub fn map_device(&mut self, handle: usize, bar: usize) -> Result<usize, DriverError> {
        let held = self.devices.get(handle).and_then(Option::as_ref).ok_or(DriverError::BadHandle)?;
        let phys = held.device.memory_bar(bar).ok_or(DriverError::NotFound)?;
        let size = held.device.memory_bar_size(bar).ok_or(DriverError::NotFound)?;
        // Больше шестнадцати мегабайт окна регистров у наших устройств не
        // бывает; память видеокарты — не наш случай.
        if size > 16 * 1024 * 1024 || phys.as_u64() % PAGE_SIZE as u64 != 0 {
            return Err(DriverError::NoMemory);
        }
        let pages = (size as usize).div_ceil(PAGE_SIZE);
        let base = self.reserve_device(pages)?;
        // SAFETY: адрес — BAR устройства, которое принадлежит программе; кадров
        // пула под ним нет, и разбор их туда не вернёт (область снимается
        // `unmap_range_keep`, см. `release_devices`).
        let mapped = unsafe {
            self.space.map_frames(
                VirtAddr::new(base),
                phys,
                pages,
                PageFlags::READ | PageFlags::WRITE | PageFlags::USER | PageFlags::DEVICE,
            )
        };
        mapped.map_err(|_| DriverError::NoMemory)?;
        self.remember(Mapping { base, pages, blocks: 0, source: Source::Device });
        Ok(base)
    }

    /// Размер BAR `bar` устройства `handle` в байтах, без отображения
    /// (`SYS_DEVICE_MAP` с `DEVICE_MAP_SIZE`, 11.12). BAR памяти, а с 13.12 и
    /// BAR портов (число портов).
    pub fn device_bar_size(&self, handle: usize, bar: usize) -> Result<u64, DriverError> {
        let held = self.devices.get(handle).and_then(Option::as_ref).ok_or(DriverError::BadHandle)?;
        if let Some((_, ports)) = held.io.get(bar).copied().flatten() {
            return Ok(u64::from(ports));
        }
        held.device.memory_bar(bar).ok_or(DriverError::NotFound)?;
        held.device.memory_bar_size(bar).ok_or(DriverError::NotFound)
    }

    /// Ждать прерывания устройства `handle` не дольше `ms`.
    pub fn arm_device(&mut self, handle: usize) -> Result<usize, DriverError> {
        let held = self.devices.get_mut(handle).and_then(Option::as_mut).ok_or(DriverError::BadHandle)?;
        let slot = held.slot;
        if held.intx {
            // Программа разобралась с прошлым прерыванием — линия снова её.
            // Если устройство всё ещё держит признак, обработчик сработает
            // сразу же, и ожидание вернётся с ним.
            // SAFETY: обработчик места стоит на линии с `open_device`.
            unsafe { held.device.enable_intx() };
            return Ok(slot);
        }
        if !held.msi_on {
            let msi = held.device.msi().ok_or(DriverError::NoInterrupts)?;
            if SLOT_MSI_ADDRESS[slot].load(Ordering::Acquire) == 0 {
                let (address, data) =
                    crate::arch::interrupts::alloc_msi(TRAMPOLINES[slot]).ok_or(DriverError::NoInterrupts)?;
                SLOT_MSI_DATA[slot].store(data, Ordering::Release);
                SLOT_MSI_ADDRESS[slot].store(address, Ordering::Release);
            }
            let address = SLOT_MSI_ADDRESS[slot].load(Ordering::Acquire);
            let data = SLOT_MSI_DATA[slot].load(Ordering::Acquire);
            // SAFETY: обработчик места стоит с первого выделения вектора;
            // устройство принадлежит программе.
            unsafe { held.device.set_msi_vector(&msi, address, data) };
            held.msi_on = true;
        }
        Ok(slot)
    }

    /// Выделить память для DMA; вернуть адрес в программе и физический.
    /// `limit` - the highest physical address the device reaches (0 - any,
    /// 13.12): a buffer above it is given back and refused.
    pub fn dma_alloc(&mut self, len: usize, limit: u64) -> Result<(usize, u64), DriverError> {
        if self.devices.iter().all(Option::is_none) {
            // Без устройства память для DMA незачем: отдавать её некому.
            return Err(DriverError::BadHandle);
        }
        let used: usize = self.dma.iter().map(crate::mm::dma::DmaBuffer::len).sum();
        let len = len.next_multiple_of(PAGE_SIZE);
        if len == 0 || used + len > MAX_DMA_BYTES {
            return Err(DriverError::Limit);
        }
        let buffer = crate::mm::dma::alloc(len).map_err(|_| DriverError::NoMemory)?;
        if limit != 0 && buffer.phys().as_u64() + len as u64 - 1 > limit {
            // SAFETY: the buffer was not told to anyone yet.
            unsafe { crate::mm::dma::free(&buffer) };
            return Err(DriverError::NoMemory);
        }
        let pages = len / PAGE_SIZE;
        let base = match self.reserve_device(pages) {
            Ok(base) => base,
            Err(err) => {
                // SAFETY: буфер ещё никому не сообщён.
                unsafe { crate::mm::dma::free(&buffer) };
                return Err(err);
            }
        };
        // SAFETY: кадры окна DMA принадлежат буферу, пока он не отдан в
        // `release_devices`; атрибут тот же, что у отображения ядра, — второго
        // псевдонима с другим кешированием не появляется.
        let mapped = unsafe {
            self.space.map_frames(
                VirtAddr::new(base),
                buffer.phys(),
                pages,
                PageFlags::READ | PageFlags::WRITE | PageFlags::USER | PageFlags::DMA,
            )
        };
        if mapped.is_err() {
            // SAFETY: см. выше.
            unsafe { crate::mm::dma::free(&buffer) };
            return Err(DriverError::NoMemory);
        }
        let phys = buffer.phys().as_u64();
        self.remember(Mapping { base, pages, blocks: 0, source: Source::Device });
        self.dma.push(buffer);
        Ok((base, phys))
    }

    /// Место в области памяти по запросу под `pages` страниц — без кадров.
    fn reserve_device(&self, pages: usize) -> Result<usize, DriverError> {
        let bytes = pages.checked_mul(PAGE_SIZE).ok_or(DriverError::NoMemory)?;
        self.reserve(bytes, PAGE_SIZE).map(|(base, _)| base).map_err(|err| match err {
            MmapError::Limit => DriverError::Limit,
            _ => DriverError::NoMemory,
        })
    }

    /// Отдать всё, что программа взяла как драйвер. См. заголовок модуля.
    ///
    /// Возвращает, отдано ли хоть одно устройство: тогда вызывающий, уже без
    /// замка программ, говорит переписи «изменилось» (`devices::changed`).
    pub fn release_devices(&mut self) -> bool {
        let mut released = 0usize;
        for held in self.devices.iter_mut().filter_map(Option::take) {
            // The program's network interface goes first: its ring is about to
            // be given back, and the stack must not touch it any more.
            crate::net::ldhost::detach(held.slot);
            crate::wifi::ldhost::detach(held.slot);
            crate::block::ldhost::detach(held.slot);
            // SAFETY: устройство принадлежало программе, и она кончилась.
            unsafe { held.device.quiesce() };
            // Линия гаснет со стороны устройства (`quiesce` ставит `Interrupt
            // Disable`) раньше, чем обработчик места перестанет его знать.
            *SLOT_LINE_DEVICE[held.slot].lock() = None;
            crate::devices::unclaim(held.device.address);
            SLOT_PENDING[held.slot].store(0, Ordering::Release);
            SLOT_OWNER[held.slot].store(0, Ordering::Release);
            kprintln!("  driver      : {} is free again", held.device.address);
            released += 1;
        }
        if released == 0 && self.dma.is_empty() {
            return false;
        }
        let regions: Vec<(usize, usize)> = self
            .mappings
            .iter()
            .filter(|region| matches!(region.source, Source::Device))
            .map(|region| (region.base, region.pages))
            .collect();
        for (base, pages) in regions {
            // SAFETY: области `Device` отображены `map_frames` на чужие кадры
            // (окно регистров или окно DMA); в пул они не уезжают.
            unsafe { self.space.unmap_range_keep(VirtAddr::new(base), pages) };
        }
        self.mappings.retain(|region| !matches!(region.source, Source::Device));
        for buffer in self.dma.drain(..) {
            // SAFETY: устройству выключено управление шиной выше, отображение
            // в программе снято — буфер больше не видит никто.
            unsafe { crate::mm::dma::free(&buffer) };
        }
        released > 0
    }
}

/// `<name> (linux)` of a driver of the host that came by name
/// (`NETDEV_DRIVER_NAMED`, 13.12), `<name> (rust)` of a driver on
/// `fossai-driver` (`NETDEV_DRIVER_RUST`, 21.12), kept for the life of the kernel: the card,
/// the census and the report hold `&'static str`. One string per driver name,
/// so a host that restarts does not leak.
fn hosted_name(driver: &str, kind: &str) -> &'static str {
    static NAMES: crate::sync::SpinLock<Vec<&'static str>> = crate::sync::SpinLock::new(Vec::new());
    let wanted = alloc::format!("{driver} ({kind})");
    let mut names = NAMES.lock();
    if let Some(known) = names.iter().find(|known| **known == wanted) {
        return known;
    }
    let leaked: &'static str = alloc::boxed::Box::leak(wanted.into_boxed_str());
    names.push(leaked);
    leaked
}

/// Ждать прерывания места `slot` не дольше `ms`; вернуть, сколько пришло.
///
/// Вне замка программы: спать, держа его, значило бы остановить её потоки.
pub fn wait(slot: usize, ms: u64) -> u64 {
    let pending = SLOT_PENDING[slot].swap(0, Ordering::AcqRel);
    if pending > 0 {
        return pending;
    }
    sched::block_on_irq_until(source(slot), ms, || SLOT_PENDING[slot].load(Ordering::Acquire) > 0);
    SLOT_PENDING[slot].swap(0, Ordering::AcqRel)
}

/// Сколько устройств может держать программа — сверка с договором.
const _: () = assert!(MAX_DEVICES == 2);
