//! Перепись устройств — то, что показывает диспетчер устройств (фаза С7).
//!
//! # Откуда берутся сведения
//!
//! Отдельного реестра устройств в ядре не было: каждый драйвер сам искал на
//! шине своё, поднимал и говорил об этом одной строкой журнала. Человеку с
//! Windows нужен ответ на другой вопрос — что стоит в машине, чем оно
//! обслуживается и у чего драйвера нет, — и этот модуль собирает его из
//! четырёх источников, ничего не храня сверх необходимого:
//!
//! * **PCI** обходится заново на каждый вопрос. Запомненный список устарел бы
//!   на первом же горячем подключении, а обход шины — это десятки чтений
//!   конфигурационного пространства, не работа.
//! * **Кто что поднял** — отметки драйверов ([`claim`]), по адресу функции.
//!   Отметка ставится там, где устройство действительно заработало, а не где
//!   найдено: «нашёл, но не поднял» — это ровно тот случай, ради которого окно
//!   открывают.
//! * **USB** — сводки драйверов xHCI и OHCI, те же, что печатает оболочка.
//! * **Диски** — сводка, запомненная при загрузке ([`remember_disk`]): после
//!   неё носители уходят в разбор разделов, и спросить их второй раз не у кого.
//!
//! С 03.12 у переписи есть поколение ([`changed`], [`wait_changed`]): служба
//! `drvd` ждёт на нём горячего подключения, а не опрашивает шину в цикле.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

use crate::pci;
use crate::sync::SpinLock;

/// Сколько отметок драйверов помещается. Массив, а не `Vec`: отметку ставят
/// из пути запуска драйвера, и выделять память под замком там незачем.
const CLAIMS_MAX: usize = 32;

/// Сколько дисков помнит сводка.
const DISKS_MAX: usize = 16;

static CLAIMS: SpinLock<[Option<(pci::Address, &'static str)>; CLAIMS_MAX]> =
    SpinLock::new([None; CLAIMS_MAX]);

#[derive(Clone, Copy)]
struct Disk {
    kind: &'static str,
    unit: usize,
    sectors: u64,
}

static DISKS: SpinLock<[Option<Disk>; DISKS_MAX]> = SpinLock::new([None; DISKS_MAX]);

// ---------------------------------------------------------------------------
// Поколение переписи: «что-то поменялось» (03.12, горячее подключение)
// ---------------------------------------------------------------------------

/// Номер поколения переписи. Растёт на каждом известном ядру изменении:
/// драйвер-программа взяла или отдала устройство, USB-устройство пришло или
/// ушло (зовёт [`changed`] драйвер шины). Начинается с единицы — ноль в
/// договоре `SYS_DEVICES` значит «перепись, а не ожидание».
static GENERATION: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

/// Перепись изменилась: разбудить тех, кто ждёт (служба `drvd`).
///
/// Звать можно отовсюду, кроме обработчика прерывания с уже взятым замком
/// планировщика: будит через [`crate::sched::wake_irq`]. Драйвер USB зовёт её
/// на подключении и отключении устройства — тогда `drvd` узнаёт о нём сразу, а
/// не на следующем обходе по таймеру. Горячее подключение PCI ядро само не
/// замечает (прерывания корневых портов не обслуживаются), его ловит обход
/// шины `drvd` раз в несколько секунд.
pub fn changed() {
    GENERATION.fetch_add(1, core::sync::atomic::Ordering::AcqRel);
    crate::sched::wake_irq(crate::irq::source::DEVICES);
}

/// Нынешнее поколение переписи.
#[must_use]
pub fn generation() -> u32 {
    GENERATION.load(core::sync::atomic::Ordering::Acquire)
}

/// Ждать, пока поколение не уйдёт от `seen`, но не дольше `ms`; вернуть
/// нынешнее. Ответ, равный `seen`, значит «срок вышел, ничего не случилось».
pub fn wait_changed(seen: u32, ms: u64) -> u32 {
    if generation() == seen {
        crate::sched::block_on_irq_until(crate::irq::source::DEVICES, ms, || generation() != seen);
    }
    generation()
}

/// Отметить устройство на шине PCI как поднятое драйвером `driver`.
///
/// Повторная отметка того же адреса ничего не меняет: драйвер, поднимающий
/// устройство второй раз после сброса, остаётся тем же драйвером.
pub fn claim(address: pci::Address, driver: &'static str) {
    let mut claims = CLAIMS.lock();
    if claims.iter().flatten().any(|(known, _)| *known == address) {
        return;
    }
    if let Some(slot) = claims.iter_mut().find(|slot| slot.is_none()) {
        *slot = Some((address, driver));
    }
}

/// Отпустить устройство: драйвер-программа кончилась (веха «драйверы», Д1).
pub fn unclaim(address: pci::Address) {
    for slot in CLAIMS.lock().iter_mut() {
        if slot.is_some_and(|(known, _)| known == address) {
            *slot = None;
        }
    }
}

/// The program that holds a device says what it made of it (`e1000 (linux)`):
/// the census names the claim by this word, and `devnames::origin` looks it up.
pub fn reclaim(address: pci::Address, driver: &'static str) {
    for slot in CLAIMS.lock().iter_mut() {
        if let Some((known, name)) = slot.as_mut() {
            if *known == address {
                *name = driver;
            }
        }
    }
}

/// Кто занял устройство, если занял.
pub fn claimed_by(address: pci::Address) -> Option<&'static str> {
    claimed(address)
}

fn claimed(address: pci::Address) -> Option<&'static str> {
    CLAIMS
        .lock()
        .iter()
        .flatten()
        .find(|(known, _)| *known == address)
        .map(|(_, driver)| *driver)
}

/// Запомнить найденный при загрузке диск.
pub fn remember_disk(kind: &'static str, unit: usize, sectors: u64) {
    let mut disks = DISKS.lock();
    if let Some(slot) = disks.iter_mut().find(|slot| slot.is_none()) {
        *slot = Some(Disk { kind, unit, sectors });
    }
}

/// Что это за устройство — по классу. Слова английские: это договор с
/// программой, переводит она.
fn class_name(class: u8, subclass: u8, prog_if: u8) -> &'static str {
    match (class, subclass, prog_if) {
        (0x01, 0x00, _) => "scsi storage controller",
        (0x01, 0x01, _) => "ide controller",
        (0x01, 0x06, 0x01) => "sata controller (ahci)",
        (0x01, 0x06, _) => "sata controller",
        (0x01, 0x08, 0x02) => "nvme controller",
        (0x01, _, _) => "storage controller",
        (0x02, 0x00, _) => "ethernet controller",
        (0x02, _, _) => "network controller",
        (0x03, 0x00, _) => "vga display",
        (0x03, _, _) => "display controller",
        (0x04, _, _) => "multimedia controller",
        (0x05, _, _) => "memory controller",
        (0x06, 0x00, _) => "host bridge",
        (0x06, 0x01, _) => "isa bridge",
        (0x06, 0x04, _) => "pci bridge",
        (0x06, _, _) => "bridge",
        (0x07, _, _) => "communication controller",
        (0x08, _, _) => "system peripheral",
        (0x09, _, _) => "input controller",
        (0x0C, 0x03, 0x00) => "usb controller (uhci)",
        (0x0C, 0x03, 0x10) => "usb controller (ohci)",
        (0x0C, 0x03, 0x20) => "usb controller (ehci)",
        (0x0C, 0x03, 0x30) => "usb controller (xhci)",
        (0x0C, 0x03, _) => "usb controller",
        (0x0C, 0x05, _) => "smbus controller",
        (0x0C, _, _) => "serial bus controller",
        (0x00, _, _) => "unclassified device",
        _ => "other device",
    }
}

/// Драйвер устройства и его состояние.
///
/// Состояния: `active` — драйвер поднял устройство; `idle` — драйвер для
/// такого устройства в ядре есть, но этим устройством он не занят (второй
/// контроллер, адаптер экрана до первой смены режима, устройство, которое не
/// поднялось); `none` — драйвера нет; `not-needed` — мосты и SMBus: их
/// настраивает прошивка, и «нет драйвера» у них означало бы тревогу на ровном
/// месте.
fn driver_for(device: &pci::Device) -> (&'static str, &'static str) {
    if let Some(driver) = claimed(device.address) {
        return (driver, "active");
    }
    // A card `/etc/drivers.cfg` (or the test setting) gives to the Linux
    // layer has no native driver here (13.12): `drvd` starts the host for it.
    if crate::net::ldhost::reserved(device) {
        return ("-", "none");
    }
    let known = match (device.vendor, device.device, device.class, device.subclass, device.prog_if) {
        (pci::VENDOR_VIRTIO, pci::DEVICE_VIRTIO_BLK_LEGACY | pci::DEVICE_VIRTIO_BLK_MODERN, ..) => {
            Some("virtio-blk")
        }
        (pci::VENDOR_VIRTIO, pci::DEVICE_VIRTIO_NET_LEGACY | pci::DEVICE_VIRTIO_NET_MODERN, ..) => {
            Some("virtio-net")
        }
        (vendor, model, ..) if crate::net::e1000::supports(vendor, model) && !crate::net::ldhost::reserved(device) => {
            Some("e1000")
        }
        (vendor, model, ..) if crate::net::intel_gbe::supports(vendor, model) => crate::net::intel_gbe::driver_for(vendor, model),
        (vendor, model, ..) if crate::net::r8169::supports(vendor, model) => crate::net::r8169::driver_for(vendor, model),
        (vendor, model, ..) if crate::net::iwlwifi::supports(vendor, model) && !crate::net::ldhost::reserved(device) => Some("iwlwifi"),
        (vendor, model, ..) if crate::net::atl1c::supports(vendor, model) => Some("atl1c"),
        (vendor, model, ..) if crate::net::igc::supports(vendor, model) => Some("igc"),
        (vendor, model, ..) if crate::net::alx::supports(vendor, model) => Some("alx"),
        // Broadcom tg3, Marvell sky2, Aquantia atlantic (03.12).
        (vendor, model, ..) if bcm_nic::ids::supports(vendor, model) => bcm_nic::ids::driver_for(vendor, model),
        (vendor, model, ..) if yukon_nic::ids::supports(vendor, model) => yukon_nic::ids::driver_for(vendor, model),
        (vendor, model, ..) if aq_nic::ids::supports(vendor, model) => aq_nic::ids::driver_for(vendor, model),
        (0x1234, 0x1111, ..) => Some("bochs vbe"),
        (_, _, 0x01, 0x06, 0x01) => Some("ahci"),
        (_, _, 0x01, 0x08, 0x02) => Some("nvme"),
        (_, _, 0x0C, 0x03, 0x30) => Some("xhci"),
        (_, _, 0x0C, 0x03, 0x20) => Some("ehci"),
        (_, _, 0x0C, 0x03, 0x10) => Some("ohci"),
        _ => None,
    };
    match known {
        // Драйверы USB отметок не ставят: у них своя сводка, и она же отвечает,
        // работает ли контроллер. xHCI знает свои контроллеры поимённо (фаза
        // 68m); у OHCI и EHCI на машине с двумя оба окажутся «active», и это
        // названный предел, а не догадка.
        Some("xhci") if crate::usb::xhci::drives(device.address) => ("xhci", "active"),
        Some("ohci") if crate::usb::ohci::summary().is_some() => ("ohci", "active"),
        Some("ehci") if crate::usb::ehci::summary().is_some() => ("ehci", "active"),
        // Intel Wi-Fi (03.12): `firmware` while the firmware file is missing -
        // `drvd` then installs the package `wifi-iwlwifi`.
        Some("iwlwifi") => ("iwlwifi", crate::net::iwlwifi::census_state(device.address)),
        Some(driver) => (driver, "idle"),
        None if device.class == 0x06 => ("-", "not-needed"),
        // Контроллер SMBus (`0c:05`): через него читают датчики и SPD памяти,
        // а системе он не нужен ни для чего. «Нет драйвера» у него — тревога
        // на ровном месте, и хуже: служба `drvd` на каждой загрузке спрашивала
        // бы о нём репозиторий (Д4). На x86-64 стенда это ICH9 `8086:2930`,
        // и спрашивала бы она настоящий сервер из каждого сетевого сценария.
        None if device.class == 0x0C && device.subclass == 0x05 => ("-", "not-needed"),
        // Intel Management Engine (`8086:xxxx`, класс 07:80): прошивка в
        // чипсете со своим процессором; системе от него ничего не нужно, а
        // «нет драйвера» гнало бы `drvd` в репозиторий на каждой загрузке
        // (0.8, ASUS K53SD: `8086:1c3a`).
        None if device.vendor == 0x8086 && device.class == 0x07 && device.subclass == 0x80 => ("-", "not-needed"),
        None => ("-", "none"),
    }
}

/// Devices that are not on the bus but are reported as if they were, with
/// no driver (03.12, the harness: `devices fake 17cb:1107` lets `drvd` pick
/// the package of a card QEMU cannot emulate — only the choice of package
/// is checked, nothing drives the fake).
/// 21.12: with a subsystem (`devices fake 14e4:4365/105b:e071` - BCM43142 of
/// a Sony VAIO, which a package naming `14e4:4365/14e4:4365` must not take).
static FAKE: SpinLock<Vec<(u16, u16, Option<(u16, u16)>)>> = SpinLock::new(Vec::new());

/// Add a fake device to the census (harness only, see [`FAKE`]).
pub fn add_fake(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) {
    {
        let mut fake = FAKE.lock();
        if fake.iter().any(|(v, d, _)| (*v, *d) == (vendor, device)) || fake.len() >= 4 {
            return;
        }
        fake.push((vendor, device, subsystem));
    }
    match subsystem {
        Some((sub_vendor, sub_device)) => crate::kprintln!(
            "  devices     : fake device {vendor:04x}:{device:04x} (subsystem {sub_vendor:04x}:{sub_device:04x}) added to the census (no driver, nothing behind it)"
        ),
        None => crate::kprintln!(
            "  devices     : fake device {vendor:04x}:{device:04x} added to the census (no driver, nothing behind it)"
        ),
    }
    changed();
}

/// Перепись текстом — ответ `SYS_DEVICES`. Договор строк — у
/// `user_abi::SYS_DEVICES`.
pub fn report() -> String {
    let mut out = String::new();
    for (index, (vendor, device, subsystem)) in FAKE.lock().iter().enumerate() {
        let subsystem = subsystem.map_or(String::from("-"), |(v, d)| alloc::format!("{v:04x}:{d:04x}"));
        let _ = writeln!(out, "pci\t0000:ff:1f.{index}\t{vendor:04x}:{device:04x}\tnetwork controller\t-\tnone\tno interrupt\t-\t{subsystem}\t02:80:00");
    }

    // Системные устройства (фаза 69d): процессоры, память, прошивка, кадровый
    // буфер. Это не шина, но человек ищет их в диспетчере устройств первыми —
    // «сколько у меня ядер и памяти».
    for cpu in 0..crate::smp::online() {
        let _ = writeln!(out, "sys\tcpu {cpu}\t{}\tprocessor\tkernel\tactive", crate::arch::ARCH_NAME);
    }
    // Память — из снимка стола, а не из пула кадров: перепись спрашивают и
    // «Параметры» под замком стола, и брать под ним замок пула незачем.
    let (_, total_mib) = crate::ui::memory_mib();
    let _ = writeln!(out, "sys\tmemory\t{total_mib} MiB\tmemory\tkernel\tactive");
    let _ = writeln!(out, "sys\tfirmware\tUEFI\tfirmware\t-\tnot-needed");
    let _ = writeln!(out, "sys\tdisplay\t{}\tframebuffer\t{}\tactive", crate::display::driver(), crate::display::driver());

    let rsdp = crate::acpi::rsdp();
    // Без ACPI шина бывает только из дерева устройств — `discover` найдёт её сам.
    if rsdp != 0 || pci::has_tree_host() {
        // SAFETY: RSDP из хэндоффа, прямое отображение активно; обход шины
        // только читает конфигурационное пространство.
        if let Ok(root) = unsafe { pci::Root::discover(rsdp) } {
            // Сначала собрать, потом спрашивать драйверы: сводка USB берёт
            // замок контроллера, и держать под ним обход шины незачем.
            let mut found: Vec<pci::Device> = Vec::new();
            // SAFETY: см. выше.
            unsafe {
                pci::for_each(&root, |device| {
                    found.push(*device);
                    true
                });
            }
            for device in &found {
                let (driver, state) = driver_for(device);
                // Седьмое поле — способ прерывания (фаза 69d, вкладка
                // «Ресурсы» диспетчера устройств).
                // Поля 8-10 (11.12, отчёт об ошибках): происхождение драйвера,
                // подсистема `vvvv:dddd` (по ней ищут точную модель платы) и
                // код класса `cc:ss:pp` (по нему программа называет устройство).
                let _ = writeln!(
                    out,
                    "pci\t{}\t{:04x}:{:04x}\t{}\t{driver}\t{state}\t{}\t{}\t{}\t{:02x}:{:02x}:{:02x}",
                    device.address,
                    device.vendor,
                    device.device,
                    class_name(device.class, device.subclass, device.prog_if),
                    signalling(device),
                    origin(driver),
                    subsystem(device),
                    device.class,
                    device.subclass,
                    device.prog_if,
                );
                // Поле 11 (14.12) — причина словами у драйвера, который есть,
                // но устройство не поднял (`failed`): Intel Wi-Fi с упавшей
                // микропрограммой. Строка без причины остаётся из десяти полей.
                if state == "failed" {
                    let note = if driver == "iwlwifi" { crate::net::iwlwifi::census_note(device.address) } else { None };
                    let note = note.unwrap_or_else(|| String::from("the driver could not start the device"));
                    out.pop();
                    let _ = writeln!(out, "\t{note}");
                }
            }
        }
    }

    if let Some(summary) = crate::usb::xhci::summary() {
        usb_lines(&mut out, "xhci", &summary.attached);
    }
    if let Some(summary) = crate::usb::ohci::summary() {
        usb_lines(&mut out, "ohci", &summary.attached);
    }
    if let Some(summary) = crate::usb::ehci::summary() {
        usb_lines(&mut out, "ehci", &summary.attached);
    }

    // Устройства ввода, которых нет на шине PCI: PS/2 и I2C-HID из ACPI.
    input_lines(&mut out);

    for disk in DISKS.lock().iter().flatten() {
        let _ = writeln!(
            out,
            "disk\t{} #{}\t{} MiB\tdisk\t{}\tactive",
            disk.kind,
            disk.unit,
            disk.sectors / 2048,
            disk.kind
        );
    }
    out
}

/// Перепись шины словами — для журнала загрузки и для команды `pci`.
///
/// # Почему один текст на двоих
///
/// Потому что на чужой машине свидетельство одно — фотография экрана. Строка в
/// журнале загрузки и строка, которую печатает оболочка, обязаны совпадать
/// дословно: иначе человек фотографирует одно, а я ищу в коде другое. Ноутбук
/// ASUS K53SD стоил двух ночей ровно потому, что список устройств в системе был,
/// а идентификаторов в нём не было: класс «сетевой адаптер» не говорит, какой
/// драйвер писать, а `1969:1083` говорит.
#[must_use]
pub fn census_text() -> String {
    let mut out = String::new();
    let rsdp = crate::acpi::rsdp();
    if rsdp == 0 && !pci::has_tree_host() {
        let _ = writeln!(out, "no ACPI tables and no PCIe in the device tree, so no PCI bus here");
        return out;
    }
    // SAFETY: RSDP из хэндоффа, прямое отображение активно; обход шины только
    // читает конфигурационное пространство.
    let Ok(root) = (unsafe { pci::Root::discover(rsdp) }) else {
        let _ = writeln!(out, "no PCI bus on this machine");
        return out;
    };

    let mut found: Vec<pci::Device> = Vec::new();
    // SAFETY: см. выше.
    unsafe {
        pci::for_each(&root, |device| {
            found.push(*device);
            true
        });
    }

    let mut without = 0usize;
    for device in &found {
        let (driver, state) = driver_for(device);
        let verdict = match state {
            "active" => alloc::format!("{driver}, working"),
            "idle" => alloc::format!("{driver} is in this kernel, but not on this device"),
            // 14.12: the driver took the device and failed to start it.
            "failed" => {
                without += 1;
                let why = if driver == "iwlwifi" { crate::net::iwlwifi::census_note(device.address) } else { None };
                alloc::format!("{driver} took this device but could not start it: {}", why.as_deref().unwrap_or("see the log"))
            }
            "not-needed" => String::from("set up by the firmware, no driver needed"),
            "firmware" => {
                without += 1;
                alloc::format!("{driver} is in this kernel and waits for its firmware package")
            }
            // ath12k (03.12): the driver is here, the firmware comes in a package.
            _ if crate::net::ath12k::census_note(device.address).is_some() => {
                without += 1;
                String::from(crate::net::ath12k::census_note(device.address).unwrap_or("ath12k"))
            }
            _ => {
                without += 1;
                String::from("NO DRIVER IN THIS KERNEL")
            }
        };
        let signalling = signalling(device);
        let _ = writeln!(
            out,
            "{} {:04x}:{:04x} class {:02x}:{:02x}:{:02x} {:<24} {:<16} -- {verdict}",
            device.address,
            device.vendor,
            device.device,
            device.class,
            device.subclass,
            device.prog_if,
            class_name(device.class, device.subclass, device.prog_if),
            signalling,
        );
    }
    let _ = writeln!(out, "{} function(s) on the bus, {without} of them without a driver", found.len());
    out
}

/// Чем устройство умеет прерывать.
///
/// Спрашивается у самого устройства, а не берётся из справочника: «у этой
/// модели есть MSI» — утверждение о модели, а нужно утверждение об этой
/// машине. Без этого вопрос «почему драйвер остался на опросе» приходится
/// выяснять правкой кода.
fn signalling(device: &pci::Device) -> String {
    match (device.msix(), device.msi()) {
        (Some(msix), _) => alloc::format!("MSI-X x{}", msix.vectors),
        (None, Some(_)) => String::from("MSI"),
        // У устройства без MSI остаётся линия, и её номер — не свойство
        // устройства, а разводка платы: он приходит из таблицы прошивки.
        // «INTA» без номера означало бы, что маршрутизация не прочитана, и это
        // разные положения дел, которые нельзя показывать одинаково.
        (None, None) => match device.interrupt_pin() {
            None => String::from("no interrupt"),
            Some(pin) => {
                let name = ["INTA", "INTB", "INTC", "INTD"][usize::from(pin)];
                match crate::irq::routing::line_for(device.address, pin) {
                    Some(line) => alloc::format!("{name} -> GSI {}", line.gsi),
                    None => alloc::format!("{name}, line unknown"),
                }
            }
        },
    }
}

/// Напечатать перепись в журнал загрузки.
///
/// Зовётся поздно — когда драйверы уже отметились: перепись, снятая до них,
/// объявила бы «драйвера нет» у всего сразу и этим соврала бы.
pub fn log_census() {
    crate::kprintln!();
    crate::kprintln!("---- devices ----------------------------------------------------");
    for line in census_text().lines() {
        crate::kprintln!("  bus         : {line}");
    }
}

fn usb_lines(out: &mut String, driver: &str, attached: &[crate::usb::Attached]) {
    // Поле 7 пусто (у USB нет способа прерывания), поле 8 - происхождение
    // драйвера контроллера.
    for device in attached.iter().filter(|device| device.port != 0) {
        let _ = writeln!(
            out,
            "usb\tport {}\t{:04x}:{:04x}\t{}\t{driver}\tactive\t\t{}",
            device.port,
            device.vendor,
            device.product,
            device.kind,
            origin(driver),
        );
    }
}

/// Происхождение драйвера по его имени в переписи: `native`, `linux-port`,
/// `linux-layer` или `unknown`; `-` у устройства без драйвера.
///
/// Таблица - `devnames::origin::ORIGINS` (крейт проверен на хосте): новый
/// драйвер, который ставит отметку [`claim`] или отвечает из [`driver_for`],
/// добавляет туда одну строку со своим именем. Имя, которого в таблице нет,
/// честно показывается как `unknown`, а не как `native`.
#[must_use]
pub fn origin(driver: &str) -> &'static str {
    if driver == "-" { "-" } else { devnames::origin_of(driver) }
}

/// Подсистема функции (`vvvv:dddd`): производитель и модель платы, на которой
/// стоит чип. У мостов (заголовок типа 1) этих регистров нет.
fn subsystem(device: &pci::Device) -> String {
    if device.class == 0x06 {
        return String::from("-");
    }
    let word = device.config32(0x2C);
    alloc::format!("{:04x}:{:04x}", word & 0xFFFF, word >> 16)
}

/// Что нашли в ACPI: имена `_HID`/`_CID` устройств ввода на I2C/SPI. Таблицы
/// читаются один раз - перепись зовут чаще, чем что-то на машине меняется.
static ACPI_INPUT: SpinLock<Option<Vec<String>>> = SpinLock::new(None);

fn acpi_input() -> Vec<String> {
    if let Some(known) = ACPI_INPUT.lock().as_ref() {
        return known.clone();
    }
    let mut ids: Vec<String> = Vec::new();
    let rsdp = crate::acpi::rsdp();
    if rsdp != 0 {
        let mut note = |id: &str| {
            if !ids.iter().any(|known| known == id) {
                ids.push(String::from(id));
            }
        };
        // SAFETY: RSDP из хэндоффа, прямое отображение активно; таблицы только
        // читаются.
        unsafe {
            if let Ok(table) = crate::acpi::dsdt(rsdp) {
                devnames::input::scan_acpi_input(table, &mut note);
            }
            if let Ok(table) = crate::acpi::find_table(rsdp, b"SSDT") {
                devnames::input::scan_acpi_input(table, &mut note);
            }
        }
    }
    *ACPI_INPUT.lock() = Some(ids.clone());
    ids
}

/// Строки `input`: `input<TAB>место<TAB>id<TAB>что<TAB>драйвер<TAB>состояние
/// <TAB>(пусто)<TAB>происхождение<TAB>примечание`.
fn input_lines(out: &mut String) {
    let ps2 = crate::input::probe::ps2();
    if ps2.keyboard {
        let _ = writeln!(out, "input\tps/2 port 1\t-\tPS/2 клавиатура\ti8042 keyboard\tactive\t\t{}\t", origin("i8042 keyboard"));
    }
    if let Some(pointer) = ps2.pointer {
        let title = devnames::input::ps2_title(pointer.kind, pointer.mouse_id);
        // Synaptics ведёт свой драйвер (абсолютный режим, жесты); Elantech и
        // ALPS только названы, работают как обычная мышь.
        let (state, note) = match pointer.kind {
            "" | "Synaptics" => ("active", ""),
            _ => ("idle", "работает как обычная мышь: жесты и точное позиционирование не поддержаны, нативного драйвера нет"),
        };
        let _ = writeln!(
            out,
            "input\tps/2 port 2\tps2:{:02x}\t{title}\ti8042 mouse\t{state}\t\t{}\t{note}",
            pointer.mouse_id,
            origin("i8042 mouse"),
        );
    }
    for id in acpi_input() {
        let vendor = devnames::input::hid_vendor(&id).unwrap_or("");
        let _ = writeln!(
            out,
            "input\tacpi\t{id}\t{vendor}: устройство ввода на I2C/SPI (HID over I2C, ACPI)\t-\tnone\t\t-\tв ядре нет драйвера I2C-HID (шина I2C чипсета не поднята)"
        );
    }
}
