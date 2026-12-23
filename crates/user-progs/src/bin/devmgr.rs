//! Диспетчер устройств: что стоит в машине, чем оно обслуживается и у чего
//! драйвера нет (с фазы 69d — по макету Романа).
//!
//! # Зачем
//!
//! Правило вехи v0.7b: человек с Windows не должен выяснять расспросами, почему
//! «сеть не работает». Окно показывает словами каждое устройство на шине PCI,
//! на USB, каждый диск и системные устройства, драйвер ядра и его состояние.
//!
//! # Как устроено с 69d
//!
//! Как в макете: сверху панель (обновить, вид «по типу» / «по шине», поиск),
//! слева фильтры-пилюли и дерево (машина → группы → устройства), справа
//! карточка выбранного с вкладками «Общие», «Драйвер», «Ресурсы», «Сведения»,
//! «События», снизу выдвижной «Журнал ядра».
//!
//! # Что здесь из ядра
//!
//! Всё — `SYS_DEVICES`, строками; с 69d в строке PCI ещё способ прерывания
//! (`MSI-X x4`, `INTA -> GSI 11`), а системные устройства — процессоры, память,
//! прошивка, кадровый буфер — приходят строками `sys`. «События» и журнал —
//! `dmesg` через `SYS_KERNEL_COMMAND`, только у root: журнал видит всю машину.
//!
//! # Чего окно не умеет и говорит об этом
//!
//! Отключать, перезапускать и отсоединять устройства из макета нельзя:
//! драйверы живут в ядре, и выгрузить их нечем. Кнопок под это нет — кнопка,
//! которая ничего не делает, хуже отсутствующей.
//!
//! # Драйверы из пакетов (03.12)
//!
//! Драйвер, которого нет в ядре, — программа из подписанного пакета, и её
//! ищет, ставит и перезапускает служба `drvd` (от root). Вкладка «Драйвер»
//! показывает пакет и версию (реестр `/var/lib/pkg`), что служба делает с
//! устройством и что предлагает каталог в сети (её файл
//! `/var/lib/drvd/status`), а кнопки — «Найти драйвер», «Обновить драйвер»,
//! «Удалить пакет», «Сообщить о нехватке» — оставляют просьбу службе файлом в
//! `/var/lib/drvd/ask` (как `drvd find …` в оболочке) или зовут `bugreport`.
//! Сама программа работает от имени человека и ничего не ставит.
//! «Обновить» на панели заодно просит службу обойти шину заново — как
//! «Обновить конфигурацию оборудования» у Windows.

//!
//! # Встроенный драйвер или драйвер Linux (13.12)
//!
//! У некоторых карт есть оба: драйвер ядра FossAi (`iwlwifi`, `ath9k`,
//! `ath12k`, `e1000`) и драйвер Linux из пакета драйвер-хоста `ldhost`. Если
//! установленный пакет-программа называет карту в `drives`, на вкладке
//! «Драйвер» есть кнопка «Использовать драйвер Linux» (или обратная -
//! «Использовать встроенный драйвер»). Просьба уходит службе `drvd`, та
//! пишет `/etc/drivers.cfg` (`devnames::choice`); ядро читает его при
//! загрузке - изменения вступают в силу после перезагрузки.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use mini_ui::draw;
use mini_ui::iconset::{self, Fi};
use mini_ui::kit;
use mini_ui::paint::{self, Ctx, Tone, Weight};
use mini_ui::typeface::Role;
use mini_ui::{Rect, Surface};
use user_progs::app::{self, App, Spec};
use core::cell::RefCell;

use user_progs::{
    Dirent, NetInfo, SysInfo, WIN_KEY_DOWN, WIN_KEY_END, WIN_KEY_HOME, WIN_KEY_LEFT, WIN_KEY_PAGE_DOWN, WIN_KEY_PAGE_UP,
    WIN_KEY_RIGHT, WIN_KEY_UP, close, create, devices, kernel_command, netinfo, open, println, read, readdir, spawn, uptime_ms,
};

const SPEC: Spec = Spec {
    name: "devmgr",
    title: "Device Manager",
    // Устройства меняются редко — горячим подключением, — и чаще спрашивать
    // шину незачем.
    period_ms: 3_000,
};

const DEVICES_LIMIT: usize = 16 * 1024;
const REFRESH: u32 = 'r' as u32;
const VIEW: u32 = 'v' as u32;
const LOG: u32 = 'j' as u32;
const FIND: u32 = '/' as u32;
const TAB: u32 = '\t' as u32;
const ENTER: u32 = '\n' as u32;
const ESCAPE: u32 = 0x1B;
const BACKSPACE: u32 = 0x08;

const TOOLBAR_H: u32 = 52;
const CHIPS_H: u32 = 46;
const TREE_ROW_H: u32 = 32;
const TABS_H: u32 = 42;
const DRAWER_HEAD_H: u32 = 32;
const DRAWER_H: u32 = 150;
const STATUS_H: u32 = 30;

// ---------------------------------------------------------------------------
// Перепись
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bus {
    Pci,
    Usb,
    Disk,
    Sys,
    /// PS/2 and I2C-HID devices, which are not on the PCI bus (11.12).
    Input,
}

impl Bus {
    const ALL: [Self; 5] = [Self::Sys, Self::Pci, Self::Usb, Self::Input, Self::Disk];

    fn parse(text: &str) -> Option<Self> {
        match text {
            "pci" => Some(Self::Pci),
            "usb" => Some(Self::Usb),
            "disk" => Some(Self::Disk),
            "sys" => Some(Self::Sys),
            "input" => Some(Self::Input),
            _ => None,
        }
    }

    const fn tag(self) -> &'static str {
        match self {
            Self::Pci => "pci",
            Self::Usb => "usb",
            Self::Disk => "disk",
            Self::Sys => "sys",
            Self::Input => "input",
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Pci => "Шина PCI",
            Self::Usb => "USB",
            Self::Disk => "Диски",
            Self::Sys => "Система",
            Self::Input => "Ввод (PS/2, I2C)",
        }
    }

    const fn long(self) -> &'static str {
        match self {
            Self::Pci => "PCI / PCIe",
            Self::Usb => "USB",
            Self::Disk => "Блочное устройство",
            Self::Sys => "Системная плата",
            Self::Input => "PS/2 или I2C (ACPI)",
        }
    }

    const fn icon(self) -> Fi {
        match self {
            Self::Pci => Fi::Layers,
            Self::Usb => Fi::Usb,
            Self::Disk => Fi::Drive,
            Self::Sys => Fi::Cpu,
            Self::Input => Fi::Mouse,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Active,
    Idle,
    Missing,
    NotNeeded,
    /// Built-in driver without its firmware (03.12, Intel Wi-Fi).
    Firmware,
    /// The driver took the device and could not start it (14.12, Intel
    /// Wi-Fi whose firmware died); the reason is in [`Device::note`].
    Failed,
}

impl State {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "active" => Some(Self::Active),
            "idle" => Some(Self::Idle),
            "none" => Some(Self::Missing),
            "not-needed" => Some(Self::NotNeeded),
            "firmware" => Some(Self::Firmware),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }

    const fn tag(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Idle => "idle",
            Self::Missing => "none",
            Self::NotNeeded => "not-needed",
            Self::Firmware => "firmware",
            Self::Failed => "failed",
        }
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Active => "Работает",
            Self::Idle => "Драйвер есть, не занят",
            Self::Missing => "Нет драйвера",
            Self::NotNeeded => "Драйвер не нужен",
            Self::Firmware => "Нет прошивки",
            Self::Failed => "Сбой запуска",
        }
    }

    const fn tone(self) -> Tone {
        match self {
            Self::Active => Tone::Ok,
            Self::Idle => Tone::Accent,
            Self::Missing => Tone::Warn,
            Self::NotNeeded => Tone::Muted,
            Self::Firmware => Tone::Warn,
            Self::Failed => Tone::Warn,
        }
    }
}

/// Группа дерева «по типу» — как в диспетчере устройств Windows.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Cpu,
    System,
    Display,
    Network,
    Storage,
    Disks,
    Sound,
    UsbControllers,
    UsbDevices,
    Input,
    Other,
}

impl Kind {
    const ALL: [Kind; 11] = [
        Kind::Cpu,
        Kind::System,
        Kind::Display,
        Kind::Network,
        Kind::Storage,
        Kind::Disks,
        Kind::Sound,
        Kind::UsbControllers,
        Kind::UsbDevices,
        Kind::Input,
        Kind::Other,
    ];

    const fn title(self) -> &'static str {
        match self {
            Kind::Cpu => "Процессоры",
            Kind::System => "Системные устройства",
            Kind::Display => "Видеоадаптеры",
            Kind::Network => "Сетевые адаптеры",
            Kind::Storage => "Контроллеры хранения",
            Kind::Disks => "Дисковые устройства",
            Kind::Sound => "Звук и мультимедиа",
            Kind::UsbControllers => "Контроллеры USB",
            Kind::UsbDevices => "Устройства USB",
            Kind::Input => "Клавиатуры и мыши",
            Kind::Other => "Прочие устройства",
        }
    }

    const fn icon(self) -> Fi {
        match self {
            Kind::Cpu => Fi::Cpu,
            Kind::System => Fi::Layers,
            Kind::Display => Fi::Monitor,
            Kind::Network => Fi::Globe,
            Kind::Storage => Fi::Server,
            Kind::Disks => Fi::Drive,
            Kind::Sound => Fi::Bell,
            Kind::UsbControllers | Kind::UsbDevices => Fi::Usb,
            Kind::Input => Fi::Keyboard,
            Kind::Other => Fi::Warning,
        }
    }
}

struct Device {
    bus: Bus,
    place: String,
    id: String,
    what: String,
    driver: Option<String>,
    state: State,
    /// Чем устройство прерывает (только PCI, с 69d).
    signal: Option<String>,
    /// Откуда код драйвера: `native`, `linux-port`, `linux-layer`, `unknown`
    /// (с 11.12; пусто у устройства без драйвера и у ядра старее программы).
    origin: Option<String>,
    /// Подсистема `vvvv:dddd` (PCI, с 11.12).
    subsystem: Option<String>,
    /// Код класса `cc:ss:pp` (PCI, с 11.12).
    class_code: String,
    /// Примечание ядра словами (шина `input`, с 11.12).
    note: Option<String>,
}

impl Device {
    /// Строка ответа `SYS_DEVICES`. Строка другого вида пропускается, а не
    /// роняет окно: ядро новее программы вправе дописать поле.
    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split('\t');
        let bus = Bus::parse(fields.next()?)?;
        let place = fields.next()?.to_string();
        let id = fields.next()?.to_string();
        let what = fields.next()?.to_string();
        let driver = fields.next()?;
        let state = State::parse(fields.next()?)?;
        let signal = fields.next().filter(|text| !text.is_empty()).map(String::from);
        let origin = fields.next().filter(|text| !text.is_empty() && *text != "-").map(String::from);
        // PCI: подсистема и класс; шина `input`: примечание.
        let tail = fields.next().filter(|text| !text.is_empty() && *text != "-").map(String::from);
        let class_code = fields.next().unwrap_or("").to_string();
        // PCI, поле 11 (14.12): причина словами у `failed`.
        let reason = fields.next().filter(|text| !text.is_empty() && *text != "-").map(String::from);
        let (subsystem, note) = if bus == Bus::Input { (None, tail) } else { (tail, reason) };
        Some(Self { bus, place, id, what, driver: (driver != "-").then(|| driver.to_string()), state, signal, origin, subsystem, class_code, note })
    }

    fn kind(&self) -> Kind {
        let what = self.what.as_str();
        match self.bus {
            Bus::Sys if what == "processor" => Kind::Cpu,
            Bus::Sys if what == "framebuffer" => Kind::Display,
            Bus::Sys => Kind::System,
            Bus::Disk => Kind::Disks,
            Bus::Input => Kind::Input,
            Bus::Usb if what.contains("keyboard") || what.contains("mouse") || what.contains("tablet") || what.contains("pointer") => Kind::Input,
            Bus::Usb if what.contains("storage") => Kind::Disks,
            Bus::Usb if what.contains("net") => Kind::Network,
            Bus::Usb => Kind::UsbDevices,
            Bus::Pci if self.state == State::Missing && !what.contains("bridge") => Kind::Other,
            Bus::Pci if what.contains("usb") => Kind::UsbControllers,
            Bus::Pci if what.contains("network") || what.contains("ethernet") => Kind::Network,
            Bus::Pci if what.contains("display") || what.contains("vga") => Kind::Display,
            Bus::Pci if ["storage", "sata", "nvme", "ide"].iter().any(|word| what.contains(word)) => Kind::Storage,
            Bus::Pci if what.contains("multimedia") || what.contains("audio") => Kind::Sound,
            Bus::Pci => Kind::System,
        }
    }

    fn icon(&self) -> Fi {
        match self.kind() {
            Kind::Input if self.what.contains("keyboard") || self.what.contains("клавиатур") => Fi::Keyboard,
            Kind::Input => Fi::Mouse,
            Kind::System if self.what == "memory" => Fi::Memory,
            Kind::System if self.what == "firmware" => Fi::Layers,
            kind => kind.icon(),
        }
    }

    /// Строка журнала — по ней стенд проверяет перепись.
    fn log_line(&self) -> String {
        format!(
            "devmgr: {} {} {} {}: {} {}",
            self.bus.tag(),
            self.place,
            self.id,
            self.what,
            self.driver.as_deref().unwrap_or("-"),
            self.state.tag()
        )
    }

    /// Где стоит — строкой для карточки: «PCI · 00:04.0».
    fn location(&self) -> String {
        match self.bus {
            Bus::Pci => format!("PCI · {}", self.place),
            Bus::Usb => format!("USB · {}", self.place),
            Bus::Disk => self.place.clone(),
            Bus::Sys => String::from("Системная плата"),
            Bus::Input => format!("Ввод · {}", self.place),
        }
    }

    /// Откуда код драйвера, словами (`None` — драйвера нет или ядро старее).
    fn origin_title(&self) -> Option<&'static str> {
        self.driver.as_ref()?;
        self.origin.as_deref().map(devnames::origin::title)
    }

    /// Работает ли устройство через код, перенесённый из Linux.
    fn through_linux(&self) -> bool {
        self.state != State::Missing && self.origin.as_deref().is_some_and(devnames::is_linux)
    }
}

/// Класс словами — по-русски. Неизвестное слово показывается как есть.
fn russian(what: &str) -> String {
    let text = match what {
        "usb controller (xhci)" => "USB xHCI контроллер",
        "usb controller (ohci)" => "USB OHCI контроллер",
        "usb controller (ehci)" => "USB EHCI контроллер",
        "usb controller (uhci)" => "USB UHCI контроллер",
        "usb controller" => "USB-контроллер",
        "sata controller (ahci)" => "SATA-контроллер (AHCI)",
        "sata controller" => "SATA-контроллер",
        "nvme controller" => "NVMe-контроллер",
        "scsi storage controller" => "Контроллер хранения",
        "ide controller" => "IDE-контроллер",
        "storage controller" => "Контроллер хранения",
        "ethernet controller" => "Сетевой адаптер Ethernet",
        "network controller" => "Сетевой адаптер",
        "vga display" => "Видеоадаптер VGA",
        "display controller" => "Видеоадаптер",
        "multimedia controller" => "Мультимедиа",
        "memory controller" => "Контроллер памяти",
        "host bridge" => "Главный мост",
        "isa bridge" => "Мост ISA",
        "pci bridge" => "Мост PCI",
        "bridge" => "Мост",
        "communication controller" => "Контроллер связи",
        "system peripheral" => "Системное устройство",
        "input controller" => "Контроллер ввода",
        "smbus controller" => "Контроллер SMBus",
        "serial bus controller" => "Контроллер шины",
        "unclassified device" => "Неопознанное устройство",
        "other device" => "Прочее устройство",
        "keyboard" => "Клавиатура USB",
        "mouse" => "Мышь USB",
        "gamepad" => "Игровой контроллер USB",
        "tablet" => "Планшет USB",
        "disk" => "Диск",
        "processor" => "Процессор",
        "memory" => "Оперативная память",
        "firmware" => "Микропрограмма UEFI",
        "framebuffer" => "Кадровый буфер",
        other => return other.to_string(),
    };
    text.to_string()
}

/// «1 драйвер», «2 драйвера», «5 драйверов».
fn drivers_word(n: usize) -> &'static str {
    match (n % 10, n % 100) {
        (_, 11..=14) => "драйверов",
        (1, _) => "драйвер",
        (2..=4, _) => "драйвера",
        _ => "драйверов",
    }
}

/// Имя устройства в дереве: класс словами, у процессора — его номер, у диска
/// — номер носителя.
fn display_name(device: &Device) -> String {
    match device.bus {
        Bus::Sys if device.what == "processor" => format!("Процессор {} · {}", device.place.trim_start_matches("cpu "), device.id),
        Bus::Disk => format!("{} {}", russian(&device.what), device.place),
        // 16.11, Роман: «в диспетчере не нашёл RTX 3060» — у PCI было одно
        // «Видеоадаптер VGA». Теперь производитель и, где знаем, модель.
        Bus::Pci => match pci_model(&device.id) {
            Some(model) => model.to_string(),
            None => match devnames::describe_text(&device.id, &device.class_code, &device.what) {
                // 11.12: the table of `devnames` knows the model (Wi-Fi 9560,
                // card reader RTS525A, chipset I2C ...).
                Some(named) if named.exact() => named.model.unwrap_or_default().to_string(),
                // A device without a driver is named by vendor and kind, so
                // that the line says what to look for.
                Some(named) if device.state == State::Missing => format!("{named}"),
                _ => match pci_vendor(&device.id) {
                    Some(vendor) => format!("{} ({vendor})", russian(&device.what)),
                    None => russian(&device.what),
                },
            },
        },
        _ => russian(&device.what),
    }
}

/// Производитель по коду PCI (`10de:2504` → NVIDIA).
fn pci_vendor(id: &str) -> Option<&'static str> {
    Some(match id.get(..4)? {
        "10de" => "NVIDIA",
        "1002" | "1022" => "AMD",
        "8086" => "Intel",
        "10ec" => "Realtek",
        "14e4" => "Broadcom",
        "11ab" | "1148" => "Marvell",
        "1d6a" => "Aquantia",
        "168c" | "17cb" => "Qualcomm",
        "1969" => "Qualcomm Atheros",
        "15b7" => "Western Digital",
        "144d" => "Samsung",
        "1e4b" => "MAXIO",
        "1b21" => "ASMedia",
        "1af4" => "VirtIO",
        "1234" => "QEMU",
        "15ad" => "VMware",
        "80ee" => "VirtualBox",
        _ => return None,
    })
}

/// Известные модели — видеокарты, которые драйвер NVIDIA уже знает, и
/// частые соседи.
fn pci_model(id: &str) -> Option<&'static str> {
    Some(match id {
        "10de:2503" | "10de:2504" | "10de:2544" | "10de:2487" | "10de:2571" => "NVIDIA GeForce RTX 3060",
        "10de:2486" | "10de:2489" => "NVIDIA GeForce RTX 3060 Ti",
        "10de:2484" | "10de:2488" => "NVIDIA GeForce RTX 3070",
        "10de:2206" | "10de:2216" => "NVIDIA GeForce RTX 3080",
        "10de:2204" => "NVIDIA GeForce RTX 3090",
        "10de:1f08" | "10de:1f03" | "10de:1e89" => "NVIDIA GeForce RTX 2060",
        "10de:1d01" => "NVIDIA GeForce GT 1030",
        "10de:13bb" => "NVIDIA Quadro K620",
        "10de:228e" => "NVIDIA HD Audio (HDMI/DP)",
        "10ec:8125" => "Realtek RTL8125 2.5GbE",
        // Учебные карты QEMU — на них стенд проверяет драйверы из пакетов.
        "1234:11e8" => "Учебное устройство QEMU (edu)",
        "1b36:0005" => "Тестовое устройство QEMU (pci-testdev)",
        _ => return network_card(id),
    })
}

/// Network cards by the drivers' own ID tables (03.12): Intel e1000e/igb/igc
/// and Qualcomm Atheros/Killer; Broadcom tg3, Marvell sky2 and Aquantia
/// atlantic (also the models the kernel names but does not run) - named
/// as Windows names them.
fn network_card(id: &str) -> Option<&'static str> {
    let (vendor, device) = id.split_once(':')?;
    let vendor = u16::from_str_radix(vendor, 16).ok()?;
    let device = u16::from_str_radix(device, 16).ok()?;
    intel_nic::igc::product(vendor, device)
        .or_else(|| intel_nic::ids::lookup(vendor, device).map(|model| model.product))
        .or_else(|| atheros_nic::ids::lookup(vendor, device).map(|model| model.product))
        .or_else(|| bcm_nic::ids::lookup(vendor, device).map(|model| model.product))
        .or_else(|| yukon_nic::ids::lookup(vendor, device).map(|model| model.product))
        .or_else(|| aq_nic::ids::lookup(vendor, device).map(|model| model.product))
}

fn list_devices() -> Vec<Device> {
    let mut buffer = Vec::new();
    if buffer.try_reserve_exact(DEVICES_LIMIT).is_err() {
        return Vec::new();
    }
    buffer.resize(DEVICES_LIMIT, 0u8);
    let got = devices(&mut buffer);
    if got <= 0 {
        return Vec::new();
    }
    let text = core::str::from_utf8(&buffer[..(got as usize).min(buffer.len())]).unwrap_or("");
    text.lines().filter_map(Device::parse).collect()
}

/// `dmesg [слово]` ядра. Только root.
fn kernel_log(word: &str) -> Result<Vec<String>, String> {
    let mut buffer = vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let line = if word.is_empty() { String::from("dmesg") } else { format!("dmesg {word}") };
    let got = kernel_command(&line, &mut buffer);
    if got < 0 {
        return Err(match got {
            user_abi::ERR_PERMISSION => String::from("Журнал ядра виден только администратору (root)."),
            user_abi::ERR_AGAIN => String::from("Ядро занято другой командой — R, чтобы повторить."),
            code => format!("Журнал не прочитан: код {code}."),
        });
    }
    let text = core::str::from_utf8(&buffer[..got as usize]).unwrap_or("");
    Ok(text.lines().map(|line| line.trim_end().to_string()).filter(|line| !line.is_empty()).collect())
}

// ---------------------------------------------------------------------------
// Драйверы из пакетов: служба drvd и реестр (03.12)
// ---------------------------------------------------------------------------

const DRVD_ASK: &str = "/var/lib/drvd/ask";
const DRVD_STATUS: &str = "/var/lib/drvd/status";
const REGISTRY: &str = "/var/lib/pkg";
/// Имя, которым ядро называет в переписи драйвер-программу.
const PROGRAM_DRIVER: &str = "a driver program";

/// Ведёт ли устройство программа из пакета: безымянная или драйвер
/// драйвер-хоста, который ядро зовёт по имени (`e1000e (linux)`).
fn by_program(device: &Device) -> bool {
    device.driver.as_deref().is_some_and(|driver| driver == PROGRAM_DRIVER || driver.ends_with(" (linux)") || driver.ends_with(" (rust)"))
}

/// Что служба знает об устройстве — строка `device` её файла состояния.
#[derive(Clone)]
struct Served {
    place: String,
    id: String,
    state: String,
    note: String,
}

/// Предложение каталога — строка `offer`.
#[derive(Clone)]
struct Offered {
    id: String,
    version: String,
    kind: String,
}

/// Установленный пакет-драйвер.
#[derive(Clone)]
struct DriverPackage {
    name: String,
    version: String,
    program: String,
    /// `drives` of the manifest (21.12: with subsystems, `fpk::Drive`).
    drives: Vec<fpk::Drive>,
    /// Пакет несёт программу-драйвер, а не только прошивку.
    has_program: bool,
}

#[derive(Default)]
struct DrvView {
    served: Vec<Served>,
    offers: Vec<Offered>,
    packages: Vec<DriverPackage>,
    catalogue_time: u64,
    /// `/etc/drivers.cfg` (13.12): карты, отданные драйверу Linux.
    choice: String,
    /// Когда служба ответила на «Найти драйвер» (23.12): устройство и время
    /// работы системы, мс.
    answers: Vec<(String, u64)>,
    /// Установка Broadcom wl: состояние, готово, всего, пояснение - строка
    /// `/var/lib/components/status`.
    wl: Option<(String, u64, u64, String)>,
    /// Загрузка драйвера: готово и всего, байт (`/var/lib/drvd/progress`).
    progress: Option<(u64, u64)>,
    /// The machine has a network with an address (21.12): without one the
    /// catalogue waits, and the page says so.
    online: bool,
}

impl DrvView {
    fn served(&self, device: &Device) -> Option<&Served> {
        self.served.iter().find(|served| served.place == device.place && served.id == device.id)
    }

    fn offer(&self, id: &str) -> Option<&Offered> {
        self.offers.iter().find(|offer| offer.id == id)
    }

    /// The installed package that drives the device (21.12: by the subsystem
    /// too - the rule of `user_progs::medium::serves`, which `drvd` follows).
    fn package(&self, device: &Device) -> Option<&DriverPackage> {
        let (vendor, model, subsystem) = pci_triple(device)?;
        let closed = devnames::support::closed_only(vendor, model, subsystem);
        self.packages.iter().find(|package| {
            package
                .drives
                .iter()
                .any(|drive| drive.matches(vendor, model, subsystem) && (drive.subsystem.is_some() || !closed))
        })
    }
}

fn read_bytes(path: &str, limit: usize) -> Option<Vec<u8>> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 2048];
    while out.len() < limit {
        let got = read(fd, &mut chunk);
        if got <= 0 {
            break;
        }
        out.extend_from_slice(&chunk[..got as usize]);
    }
    close(fd);
    out.truncate(limit);
    Some(out)
}

fn read_drv_view() -> DrvView {
    let mut view = DrvView::default();
    let text = read_bytes(DRVD_STATUS, 64 * 1024).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields.first().copied() {
            Some("device") if fields.len() >= 9 => view.served.push(Served {
                place: fields[1].to_string(),
                id: fields[2].to_string(),
                state: fields[3].to_string(),
                note: fields[8].to_string(),
            }),
            Some("offer") if fields.len() >= 5 => view.offers.push(Offered {
                id: fields[1].to_string(),
                version: fields[3].to_string(),
                kind: fields[4].to_string(),
            }),
            Some("answer") if fields.len() >= 3 => view.answers.push((fields[1].to_string(), fields[2].parse().unwrap_or(0))),
            Some("catalogue") if fields.len() >= 2 => view.catalogue_time = fields[1].parse().unwrap_or(0),
            _ => {}
        }
    }
    view.packages = driver_packages();
    read_progress(&mut view);
    view.online = network_usable();
    view.choice =
        read_bytes(devnames::choice::PATH, 16 * 1024).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default();
    view
}

/// Ход загрузок (23.12): драйвера службой `drvd` и Broadcom wl - компонентом.
fn read_progress(view: &mut DrvView) {
    let text = |path: &str| read_bytes(path, 16 * 1024).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default();
    view.progress = text("/var/lib/drvd/progress")
        .trim()
        .split_once('\t')
        .and_then(|(done, total)| Some((done.parse().ok()?, total.parse().ok()?)));
    view.wl = text("/var/lib/components/status").lines().find(|line| line.starts_with(&format!("id={WL_PACKAGE}\t"))).map(|line| {
        let field = |key: &str| line.split('\t').find_map(|f| f.strip_prefix(key)).unwrap_or("").to_string();
        (field("state="), field("done=").parse().unwrap_or(0), field("total=").parse().unwrap_or(0), field("note="))
    });
}

/// Пакеты реестра, у которых есть поле `drives`, — пакеты-драйверы.
fn driver_packages() -> Vec<DriverPackage> {
    let mut out = Vec::new();
    let dir = open(REGISTRY);
    if dir < 0 {
        return out;
    }
    let mut names = Vec::new();
    let mut entry = Dirent::default();
    while readdir(dir, &mut entry) {
        if let Some(name) = entry.name().and_then(|file| file.strip_suffix(".pkg")) {
            names.push(name.to_string());
        }
    }
    close(dir);
    for name in names {
        // Пакеты-драйверы малы; запись больше 256 КиБ — пакет с тысячами
        // файлов, и держать её в куче окна незачем.
        let Some(bytes) = read_bytes(&format!("{REGISTRY}/{name}.pkg"), 256 * 1024) else {
            continue;
        };
        if bytes.len() >= 256 * 1024 {
            continue;
        }
        // Запись реестра — манифест без контейнера; заголовок только ради
        // разбора (так читает реестр и `pkg`).
        let header = fpk::Header {
            kind: fpk::Kind::Package,
            manifest_len: bytes.len() as u32,
            payload_len: 0,
            manifest_crc: fpk::crc32(&bytes),
            payload_crc: 0,
            signature_algorithm: 0,
            signature_len: 0,
            signature: [0u8; fpk::SIGNATURE_SIZE],
        };
        let Ok(manifest) = fpk::Manifest::parse(&header, &bytes) else {
            continue;
        };
        let drives: Vec<fpk::Drive> = manifest.drives().flatten().collect();
        if drives.is_empty() {
            continue;
        }
        out.push(DriverPackage {
            version: manifest.version().unwrap_or("?").to_string(),
            has_program: manifest.field("driver").is_some(),
            program: format!("/opt/{name}/{}", manifest.field("driver").unwrap_or("?")),
            name,
            drives,
        });
    }
    out
}

/// Оставить просьбу службе `drvd`. Каталог просьб открыт всем на запись:
/// просит человек, исполняет служба от root.
fn ask_drvd(verb: &str, argument: &str) -> bool {
    let name = if argument.is_empty() { verb.to_string() } else { format!("{verb}-{}", argument.replace(':', "_")) };
    let path = format!("{DRVD_ASK}/{name}");
    let fd = create(&path, 0o644);
    if fd >= 0 {
        close(fd);
        return true;
    }
    // Такая же просьба уже лежит — служба её ещё не забрала.
    let again = open(&path);
    if again >= 0 {
        close(again);
        return true;
    }
    false
}

/// The non-free network component of Broadcom's closed `wl` (21.12).
const WL_PACKAGE: &str = "broadcom-wl";

/// What the person agrees to before `broadcom-wl` is installed.
const WL_TERMS: &str = "Драйвер несвободный: его часть принадлежит Broadcom и даётся только для карт Broadcom, без изменений и без гарантий. FossAi её не распространяет - после согласия этот компьютер сам скачает её с сайта Broadcom (3 МБ) и проверит.";

/// The file a machine without a network needs from another computer.
const WL_FILE: &str = "hybrid-v35_64-nodebug-pcoem-6_30_223_271.tar.gz";

/// Что делать без сети - одними словами во всех случаях.
const NO_NET: &str = "Подключите телефон по USB и включите на нём «USB-модем» или вставьте сетевой кабель - драйвер найдётся сам. Нет ни того, ни другого - скачайте файл драйвера (.fpk) со страницы выпуска FossAi на GitHub на другом компьютере и вставьте флешку с ним.";

/// `vendor`, `device` and the subsystem of a device (21.12).
fn pci_triple(device: &Device) -> Option<(u16, u16, Option<(u16, u16)>)> {
    let (vendor, model) = devnames::parse_id(&device.id)?;
    Some((vendor, model, device.subsystem.as_deref().and_then(devnames::parse_id)))
}

/// Why a PCI card has no driver, if `devnames::support` knows (21.12:
/// BCM43142 - no open driver, Broadcom wl only).
fn device_note(device: &Device) -> Option<&'static str> {
    if device.bus != Bus::Pci {
        return None;
    }
    let (vendor, model, subsystem) = pci_triple(device)?;
    devnames::support::note(vendor, model, subsystem)
}

/// A network with an address, as `drvd` counts it (21.12): a card, not the
/// loopback of a machine without one, and a gateway.
fn network_usable() -> bool {
    let mut info = NetInfo::default();
    netinfo(&mut info) >= 0
        && info.present != 0
        && info.mac != [0u8; 6]
        && info.address != 0
        && info.gateway != 0
        && info.address >> 24 != 127
        && info.address & 0xFF != 127
}

/// Главное о драйвере устройства - карточкой вверху вкладки «Драйвер» (23.12,
/// Роман: «драйверов нет - как качать?»): что случилось и что делать.
struct Verdict {
    tone: Tone,
    title: String,
    text: String,
    /// Ход загрузки: готово и всего, байт (всего 0 - неизвестно).
    progress: Option<(u64, u64)>,
    /// Служба занята этим устройством: кнопка поиска ждёт.
    busy: bool,
}

impl Verdict {
    fn new(tone: Tone, title: &str, text: impl Into<String>) -> Self {
        Self { tone, title: String::from(title), text: text.into(), progress: None, busy: false }
    }

    fn busy(title: &str, text: impl Into<String>, progress: Option<(u64, u64)>) -> Self {
        Self { tone: Tone::Accent, title: String::from(title), text: text.into(), progress: Some(progress.unwrap_or((0, 0))), busy: true }
    }
}

/// «3 из 9 МБ» - или ничего, пока размер неизвестен.
fn megabytes(progress: Option<(u64, u64)>) -> String {
    let mib = |bytes: u64| (bytes + (1 << 19)) >> 20;
    match progress {
        Some((done, total)) if total >= 1 << 20 => format!("Скачано {} из {} МБ.", mib(done), mib(total)),
        Some((done, total)) if total > 0 => format!("Скачано {} из {} КБ.", done >> 10, total >> 10),
        _ => String::from("Спрашиваю сервер обновлений."),
    }
}

/// Где служба уже смотрела - одной строкой.
fn searched_text(state: &str) -> &'static str {
    match state {
        "missing" | "not-asked" => "В системе, на носителе, на сервере обновлений - нет",
        "no-network" | "waiting-network" => "В системе и на носителе - нет; на сервере - когда появится сеть",
        "unreachable" => "В системе и на носителе - нет; сервер не ответил",
        "licence" => "Свободного драйвера нет нигде",
        "declined" => "Драйвер удалён вами",
        "queued" | "searching" => "Поиск идёт",
        _ => "Ещё не искали",
    }
}

/// Кнопка вкладки «Драйвер».
#[derive(Clone, Copy, PartialEq, Eq)]
enum Act {
    Find,
    Update,
    Remove,
    Report,
    /// Отдать карту драйверу Linux из пакета (13.12).
    UseLinux,
    /// Вернуть карту встроенному драйверу.
    UseNative,
    /// Поставить несвободный компонент Broadcom wl (21.12): первое нажатие -
    /// условия лицензии, второе - согласие (окно UAC) и установка.
    Wl,
    /// Не соглашаться с лицензией (23.12).
    Cancel,
}

impl Act {
    /// Имя для строк журнала (по ним стенд целится в кнопку).
    const fn key(self) -> &'static str {
        match self {
            Act::Find => "find",
            Act::Update => "update",
            Act::Remove => "remove",
            Act::Report => "report",
            Act::UseLinux => "linux",
            Act::UseNative => "native",
            Act::Wl => "wl",
            Act::Cancel => "cancel",
        }
    }
}

/// Область содержимого вкладки — одна на рисование и на щелчок.
fn tab_area(ctx: Ctx, plan: &Plan) -> Rect {
    let pad = ctx.px(20);
    Rect::new(
        plan.detail.x + pad as i32,
        plan.detail.y + ctx.px(18) as i32,
        plan.detail.w.saturating_sub(pad * 2),
        plan.detail.h.saturating_sub(ctx.px(18)),
    )
}

// ---------------------------------------------------------------------------
// Окно
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    ByType,
    ByBus,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Working,
    Attention,
    Quiet,
}

impl Filter {
    const ALL: [Filter; 4] = [Filter::All, Filter::Working, Filter::Attention, Filter::Quiet];

    fn title(self) -> &'static str {
        match self {
            Filter::All => "Все",
            Filter::Working => "Работают",
            Filter::Attention => "Внимание",
            Filter::Quiet => "Не нужен",
        }
    }

    fn passes(self, device: &Device) -> bool {
        match self {
            Filter::All => true,
            Filter::Working => device.state == State::Active,
            Filter::Attention => matches!(device.state, State::Missing | State::Idle | State::Firmware | State::Failed),
            Filter::Quiet => device.state == State::NotNeeded,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    General,
    Driver,
    Resources,
    Details,
    Events,
}

impl Tab {
    const ALL: [Tab; 5] = [Tab::General, Tab::Driver, Tab::Resources, Tab::Details, Tab::Events];

    fn title(self) -> &'static str {
        match self {
            Tab::General => "Общие",
            Tab::Driver => "Драйвер",
            Tab::Resources => "Ресурсы",
            Tab::Details => "Сведения",
            Tab::Events => "События",
        }
    }

    fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }
}

/// Строка дерева.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Root(usize),
    Group(usize, usize),
    Device(usize),
}

struct Plan {
    toolbar: Rect,
    refresh: Rect,
    by_type: Rect,
    by_bus: Rect,
    search: Rect,
    left: Rect,
    chips: Vec<Rect>,
    tree: Rect,
    right: Rect,
    tabs: Vec<Rect>,
    detail: Rect,
    drawer: Rect,
    status: Rect,
}

impl Plan {
    fn new(ctx: Ctx, area: Rect, drawer_open: bool) -> Self {
        let status = Rect::new(area.x, area.bottom() - ctx.px(STATUS_H) as i32, area.w, ctx.px(STATUS_H));
        let drawer_h = if drawer_open { ctx.px(DRAWER_H) } else { ctx.px(DRAWER_HEAD_H) };
        let drawer = Rect::new(area.x, status.y - drawer_h as i32, area.w, drawer_h);
        let toolbar = Rect::new(area.x, area.y, area.w, ctx.px(TOOLBAR_H));
        let pad = ctx.px(12) as i32;
        let bh = ctx.px(32);
        let by = toolbar.y + (toolbar.h as i32 - bh as i32) / 2;
        let refresh = Rect::new(toolbar.x + pad, by, ctx.face(Role::Body).width("Обновить") + ctx.px(46), bh);
        let seg_w = ctx.face(Role::Body).width("По шине") + ctx.px(28);
        let by_type = Rect::new(refresh.right() + ctx.px(14) as i32, by, ctx.face(Role::Body).width("По типу") + ctx.px(28), bh);
        let by_bus = Rect::new(by_type.right(), by, seg_w, bh);
        let search_w = ctx.px(230).min(toolbar.w / 3);
        let search = Rect::new(toolbar.right() - pad - search_w as i32, by, search_w, bh);

        let body_top = toolbar.bottom();
        let body_h = (drawer.y - body_top).max(0) as u32;
        let left_w = (area.w * 2 / 5).clamp(ctx.px(260).min(area.w / 2), ctx.px(400));
        let left = Rect::new(area.x, body_top, left_w, body_h);
        let mut chips = Vec::new();
        let mut cx = left.x + pad;
        let mut cy = left.y + ctx.px(10) as i32;
        for filter in Filter::ALL {
            let w = ctx.face(Role::Caption).width(filter.title()) + ctx.px(48);
            if cx + w as i32 > left.right() - pad {
                cx = left.x + pad;
                cy += ctx.px(32) as i32;
            }
            chips.push(Rect::new(cx, cy, w, ctx.px(26)));
            cx += (w + ctx.px(6)) as i32;
        }
        let chips_bottom = cy + ctx.px(CHIPS_H - 10) as i32;
        let tree = Rect::new(left.x, chips_bottom, left.w, (left.bottom() - chips_bottom).max(0) as u32);
        let right = Rect::new(left.right(), body_top, area.w.saturating_sub(left_w), body_h);
        let tabs_y = right.y + ctx.px(84) as i32;
        let mut tabs = Vec::new();
        let mut tx = right.x + ctx.px(20) as i32;
        for tab in Tab::ALL {
            let w = ctx.face(Role::Body).width(tab.title()) + ctx.px(28);
            tabs.push(Rect::new(tx, tabs_y, w, ctx.px(TABS_H)));
            tx += w as i32;
        }
        let detail_y = tabs_y + ctx.px(TABS_H) as i32;
        let detail = Rect::new(right.x, detail_y, right.w, (right.bottom() - detail_y).max(0) as u32);
        Self { toolbar, refresh, by_type, by_bus, search, left, chips, tree, right, tabs, detail, drawer, status }
    }
}

struct Manager {
    devices: Vec<Device>,
    view: View,
    filter: Filter,
    query: String,
    searching: bool,
    collapsed: Vec<(View, usize)>,
    /// Выбранное устройство — номер в `devices`.
    selected: usize,
    tab: Tab,
    drawer: bool,
    log: Result<Vec<String>, String>,
    events: Option<(usize, Result<Vec<String>, String>)>,
    last_log: String,
    logged_selection: bool,
    hostname: String,
    /// Прокрутка дерева (20.11): колесо и полоса двигают вид, а не выбор.
    scroll: kit::Scroll,
    /// Что знает служба `drvd` (03.12): пакеты-драйверы, состояние, каталог.
    drv: DrvView,
    /// Ответ на последнюю кнопку вкладки «Драйвер».
    notice: Option<String>,
    /// «Удалить пакет» нажата один раз для этого устройства; второе нажатие
    /// («Подтвердить удаление») удаляет.
    remove_armed: Option<usize>,
    /// «Установить Broadcom wl» нажата один раз (показаны условия лицензии).
    wl_armed: Option<usize>,
    /// Места кнопок, напечатанные последними (по ним целится стенд).
    spots: RefCell<String>,
    /// Последняя строка журнала о драйвере выбранного устройства.
    told_driver: String,
    /// Последний заголовок карточки в журнале.
    told_verdict: String,
    /// «Найти драйвер» нажата: устройство и когда (время работы, мс), пока
    /// служба не ответила (23.12).
    asked: Option<(String, u64)>,
    /// Когда последний раз смотрели ход поиска ([`Manager::step`]).
    looked: u64,
}

impl Manager {
    fn new(screen_h: u32) -> Self {
        let mut manager = Self {
            devices: Vec::new(),
            view: View::ByType,
            filter: Filter::All,
            query: String::new(),
            searching: false,
            collapsed: Vec::new(),
            selected: 0,
            tab: Tab::General,
            // На экране ниже тысячи точек окно — две трети, около 530, и
            // открытый журнал оставил бы дереву пять строк: он свёрнут, пока
            // его не попросят (J или щелчок по заголовку).
            drawer: screen_h >= 1000,
            log: Ok(Vec::new()),
            events: None,
            last_log: String::new(),
            logged_selection: false,
            hostname: String::from("freeos"),
            scroll: kit::Scroll::new(),
            drv: DrvView::default(),
            notice: None,
            remove_armed: None,
            wl_armed: None,
            spots: RefCell::new(String::new()),
            told_driver: String::new(),
            told_verdict: String::new(),
            asked: None,
            looked: 0,
        };
        manager.refresh();
        manager.read_log();
        manager
    }

    fn refresh(&mut self) {
        let previous = self.devices.get(self.selected).map(|device| (device.bus, device.place.clone()));
        self.devices = list_devices();
        self.drv = read_drv_view();
        // Выбор держится за устройство, а не за номер строки: перепись
        // перечитывается каждые три секунды, и строка могла переехать.
        self.selected = previous
            .and_then(|(bus, place)| self.devices.iter().position(|device| device.bus == bus && device.place == place))
            .or_else(|| self.order().first().copied())
            .unwrap_or(0);

        let mut log = String::new();
        for device in self.devices.iter().filter(|device| device.bus != Bus::Sys) {
            log.push_str(&device.log_line());
            log.push('\n');
            // The name a network card gets from the drivers' ID tables (03.12),
            // for the harness: the same text the tree shows.
            if let Some(name) = device.bus.eq(&Bus::Pci).then(|| network_card(&device.id)).flatten() {
                log.push_str(&format!("devmgr: name {} {} '{name}'\n", device.place, device.id));
            }
            // 11.12: the human name of a device without a driver and the origin
            // of a driver, for the harness: the same words the window shows.
            if device.bus == Bus::Pci && device.state == State::Missing {
                log.push_str(&format!("devmgr: no driver {} {} '{}'\n", device.place, device.id, display_name(device)));
            }
            if let (Some(driver), Some(origin)) = (&device.driver, &device.origin) {
                log.push_str(&format!("devmgr: origin {} {driver} {origin}\n", device.place));
            }
        }
        let count = |bus: Bus| self.devices.iter().filter(|device| device.bus == bus).count();
        let missing = self.devices.iter().filter(|device| device.state == State::Missing).count();
        log.push_str(&format!(
            "devmgr: {} device(s): {} pci, {} usb, {} disk(s); {missing} without a driver",
            self.devices.len() - count(Bus::Sys),
            count(Bus::Pci),
            count(Bus::Usb),
            count(Bus::Disk)
        ));
        if log != self.last_log {
            for line in log.lines() {
                println(line);
            }
            self.last_log = log;
        }
        if self.tab == Tab::Driver {
            self.tell_driver();
        }
    }

    fn read_log(&mut self) {
        self.log = kernel_log("").map(|lines| {
            let skip = lines.len().saturating_sub(200);
            lines.into_iter().skip(skip).collect()
        });
    }

    fn passes(&self, device: &Device) -> bool {
        if !self.filter.passes(device) {
            return false;
        }
        if self.query.is_empty() {
            return true;
        }
        let query = self.query.to_lowercase();
        [display_name(device), device.what.clone(), device.id.clone(), device.driver.clone().unwrap_or_default()]
            .iter()
            .any(|text| text.to_lowercase().contains(&query))
    }

    /// Группы текущего вида: заголовок и номера устройств.
    fn groups(&self) -> Vec<(usize, Vec<usize>)> {
        let mut out = Vec::new();
        match self.view {
            View::ByType => {
                for (index, kind) in Kind::ALL.into_iter().enumerate() {
                    let members: Vec<usize> = (0..self.devices.len())
                        .filter(|at| self.devices[*at].kind() == kind && self.passes(&self.devices[*at]))
                        .collect();
                    if !members.is_empty() {
                        out.push((index, members));
                    }
                }
            }
            View::ByBus => {
                for (index, bus) in Bus::ALL.into_iter().enumerate() {
                    let members: Vec<usize> = (0..self.devices.len())
                        .filter(|at| self.devices[*at].bus == bus && self.passes(&self.devices[*at]))
                        .collect();
                    if !members.is_empty() {
                        out.push((index, members));
                    }
                }
            }
        }
        out
    }

    fn rows(&self) -> Vec<Row> {
        let groups = self.groups();
        let total = groups.iter().map(|(_, members)| members.len()).sum();
        let mut out = vec![Row::Root(total)];
        for (group, members) in groups {
            out.push(Row::Group(group, members.len()));
            if !self.collapsed.contains(&(self.view, group)) {
                out.extend(members.into_iter().map(Row::Device));
            }
        }
        out
    }

    /// Устройства в порядке дерева — по ним ходят стрелки.
    fn order(&self) -> Vec<usize> {
        self.rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Device(index) => Some(index),
                _ => None,
            })
            .collect()
    }

    fn select(&mut self, index: usize) {
        if index == self.selected || index >= self.devices.len() {
            return;
        }
        self.selected = index;
        self.events = None;
        self.notice = None;
        self.remove_armed = None;
        self.wl_armed = None;
        // Печатается **первый** выбор и только он: стенду нужна одна строка,
        // а человеку строка на каждое нажатие стрелки заливает терминал.
        if !self.logged_selection {
            if let Some(device) = self.devices.get(index) {
                println(&format!("devmgr: selected {} {} '{}'", device.bus.tag(), device.place, device.what));
            }
            self.logged_selection = true;
        }
        if self.tab == Tab::Events {
            self.read_events();
        }
        if self.tab == Tab::Driver {
            self.tell_driver();
        }
    }

    fn step(&mut self, delta: isize) {
        let order = self.order();
        if order.is_empty() {
            return;
        }
        let at = order.iter().position(|index| *index == self.selected).unwrap_or(0);
        let next = (at as isize + delta).clamp(0, order.len() as isize - 1) as usize;
        self.select(order[next]);
        // Выбор клавишей — вид едет за ним (20.11).
        if let Some(row) = self.rows().iter().position(|row| *row == Row::Device(order[next])) {
            self.scroll.follow(row);
        }
    }

    /// Видимая часть дерева, высота всех его строк и шаг строки.
    fn tree_view(&self, ctx: Ctx, plan: &Plan) -> (Rect, u32, u32) {
        let row_h = ctx.px(TREE_ROW_H);
        let tree = plan.tree;
        let view = Rect::new(tree.x, tree.y + ctx.px(6) as i32, tree.w.saturating_sub(1), tree.h.saturating_sub(ctx.px(8)));
        (view, self.rows().len() as u32 * row_h, row_h)
    }

    /// Полоса прокрутки дерева, если оно не помещается.
    fn bar(&self, ctx: Ctx, plan: &Plan) -> Option<kit::ScrollBar> {
        let (view, content, _) = self.tree_view(ctx, plan);
        kit::ScrollBar::vertical(ctx, view, content, &self.scroll)
    }

    fn set_tab(&mut self, tab: Tab) {
        if self.tab != tab {
            self.tab = tab;
            if tab == Tab::Events {
                self.read_events();
            }
            if tab == Tab::Driver {
                self.tell_driver();
            }
        }
    }

    /// Строки журнала о выбранном устройстве: по имени драйвера, а у
    /// устройства без драйвера — по месту на шине.
    fn read_events(&mut self) {
        let Some(device) = self.devices.get(self.selected) else {
            return;
        };
        let word = device.driver.clone().unwrap_or_else(|| device.place.clone());
        let word = word.split_whitespace().next().unwrap_or("").to_string();
        self.events = Some((self.selected, kernel_log(&word)));
    }

    fn group_title(&self, group: usize) -> (&'static str, Fi) {
        match self.view {
            View::ByType => {
                let kind = Kind::ALL[group];
                (kind.title(), kind.icon())
            }
            View::ByBus => {
                let bus = Bus::ALL[group];
                (bus.title(), bus.icon())
            }
        }
    }

    // -----------------------------------------------------------------------
    // Вкладка «Драйвер» (03.12): пакеты, служба drvd, кнопки
    // -----------------------------------------------------------------------

    /// Обслуживает ли устройство драйвер-программа — или могла бы.
    fn package_side(device: &Device) -> bool {
        device.bus == Bus::Pci
            && (by_program(device) || matches!(device.state, State::Missing | State::Firmware))
    }

    fn source_of(&self, device: &Device) -> String {
        match self.drv.package(device) {
            Some(package) if by_program(device) => {
                format!("Пакет {} {}", package.name, package.version)
            }
            _ => String::from("FossAi"),
        }
    }

    /// Что сказать об этом устройстве - главное, понятными словами.
    fn verdict(&self, device: &Device) -> Verdict {
        let served = self.drv.served(device).map_or("", |served| served.state.as_str());
        let online = self.drv.online;
        if self.wl_armed == Some(self.selected) {
            return Verdict::new(Tone::Warn, "Лицензия Broadcom", WL_TERMS);
        }
        // Broadcom wl ставится: ход пишет служба компонентов.
        if let Some((state, done, total, note)) = self.drv.wl.as_ref().filter(|_| self.offers_wl(device)) {
            match state.as_str() {
                "downloading" => return Verdict::busy("Скачиваю драйвер Broadcom", megabytes(Some((*done, *total))), Some((*done, *total))),
                "queued" | "unpacking" | "installing" | "waiting" => return Verdict::busy("Ставлю драйвер Broadcom", "Это займёт меньше минуты.", None),
                "network" => {
                    return Verdict::new(
                        Tone::Warn,
                        "Драйвер Broadcom ждёт сети",
                        format!("Подключите телефон по USB («USB-модем») или кабель - установка продолжится сама. Или скачайте на другом компьютере {WL_FILE} с сайта docs.broadcom.com и вставьте флешку с ним."),
                    );
                }
                "retry" | "failed" => {
                    return Verdict::new(Tone::Warn, "Драйвер Broadcom не установился", format!("{note}. Нажмите «Установить драйвер Broadcom» ещё раз."));
                }
                _ => {}
            }
        }
        // Ответа на кнопку ещё нет - или служба говорит, что занята.
        let waiting = self.asked.as_ref().is_some_and(|(id, _)| *id == device.id);
        if !by_program(device) && (waiting || matches!(served, "searching" | "queued")) {
            let note = self.drv.served(device).map_or("", |served| served.note.as_str());
            if self.drv.progress.is_some() {
                return Verdict::busy("Скачиваю драйвер", megabytes(self.drv.progress), self.drv.progress);
            }
            if note.starts_with("installing") {
                return Verdict::busy("Ставлю драйвер", "Он нашёлся на этом компьютере или на флешке.", None);
            }
            return Verdict::busy("Ищу драйвер", "Смотрю в системе и на носителе, потом на сервере обновлений.", None);
        }
        if by_program(device) {
            return match self.drv.offer(&device.id).filter(|offer| offer.kind == "update") {
                Some(offer) => Verdict::new(Tone::Accent, "Есть новая версия драйвера", format!("Стоит и работает; на сервере - {}. Нажмите «Обновить драйвер».", offer.version)),
                None => Verdict::new(Tone::Ok, "Драйвер установлен и работает", ""),
            };
        }
        if device.state == State::Firmware && served == "firmware" {
            return Verdict::new(Tone::Ok, "Прошивка установлена", "Встроенный драйвер загрузит её сам. Если карта не заработала - перезагрузите компьютер.");
        }
        let closed = pci_triple(device).is_some_and(|(v, d, s)| devnames::support::closed_only(v, d, s));
        if closed || served == "licence" {
            let mut text = String::from("Свободного драйвера для этой карты не существует - ни в FossAi, ни в Linux. Несвободный драйвер ставится здесь, с вашего согласия.");
            if !online {
                text.push_str(&format!(" Сети нет: подключите телефон по USB («USB-модем») или кабель. Или скачайте на другом компьютере {WL_FILE} с сайта docs.broadcom.com и вставьте флешку с ним."));
            }
            return Verdict::new(Tone::Warn, "Нужен драйвер Broadcom", text);
        }
        match served {
            "missing" | "not-asked" => {
                let known = device_note(device).unwrap_or("Мы не нашли его ни на этом компьютере, ни на сервере обновлений.");
                Verdict::new(Tone::Warn, "Драйвера для этого устройства пока нет", format!("{known} Нажмите «Сообщить о нехватке» - так мы узнаем, что он нужен. Остальное в компьютере работает без него."))
            }
            "no-network" | "waiting-network" => Verdict::new(Tone::Warn, "Драйвера здесь нет, а сети нет", NO_NET),
            "unreachable" if online => Verdict::new(Tone::Warn, "Драйвер не скачался", "Сервер обновлений не ответил. Проверьте интернет и нажмите «Найти драйвер» ещё раз."),
            "unreachable" => Verdict::new(Tone::Warn, "Драйвера здесь нет, а сети нет", NO_NET),
            "refused" => Verdict::new(Tone::Warn, "Драйвер не установился", "Пакет драйвера повреждён или не подписан FossAi, поэтому система его не приняла. Нажмите «Найти драйвер», чтобы скачать его заново."),
            "failed" | "restarting" => Verdict::new(Tone::Warn, "Драйвер установлен, но останавливается", "Нажмите «Найти драйвер», чтобы запустить его снова. Не помогло - «Сообщить о нехватке»: к отчёту приложится журнал."),
            "declined" => Verdict::new(Tone::Warn, "Вы удалили драйвер", "Без него устройство не работает. «Найти драйвер» поставит его снова."),
            "running" => Verdict::new(Tone::Accent, "Драйвер запускается", "Обычно это несколько секунд. Если устройство так и не заработало - нажмите «Сообщить о нехватке»."),
            "ended" => Verdict::new(Tone::Accent, "Драйвер закончил работу", ""),
            _ => Verdict::new(Tone::Warn, "Для устройства нет драйвера", "Нажмите «Найти драйвер»: система посмотрит на этом компьютере, на флешке и на сервере обновлений и поставит его сама."),
        }
    }

    /// Предлагать ли здесь Broadcom wl: карту ведёт только он (или открытый
    /// драйвер ещё не перенесён), и он ещё не работает.
    fn offers_wl(&self, device: &Device) -> bool {
        !by_program(device) && pci_triple(device).is_some_and(|(v, d, s)| devnames::support::wl_runs(v, d, s))
    }

    /// Факты под карточкой: что это за устройство и где искали.
    fn driver_facts(&self, device: &Device) -> Vec<(&'static str, String)> {
        if Self::package_side(device) {
            let mut facts = Vec::new();
            match self.drv.package(device) {
                Some(package) => {
                    facts.push(("Драйвер", format!("Пакет {} {}", package.name, package.version)));
                    if by_program(device) {
                        facts.push(("Программа", package.program.clone()));
                    }
                }
                None => {
                    let served = self.drv.served(device).map_or("", |served| served.state.as_str());
                    facts.push(("Искали", searched_text(served).to_string()));
                }
            }
            facts.push(("Устройство", display_name(device)));
            facts.push(("Идентификатор", device.id.clone()));
            if let Some(subsystem) = &device.subsystem {
                facts.push(("Подсистема", subsystem.clone()));
            }
            return facts;
        }
        match &device.driver {
            Some(driver) => {
                let mut facts = vec![
                    ("Драйвер", driver.clone()),
                    ("Происхождение", device.origin_title().unwrap_or("не определено").to_string()),
                    ("Где живёт", String::from("Встроен в ядро FossAi")),
                    ("Состояние", device.state.title().to_string()),
                    ("Выгрузка", String::from("Нельзя: драйверы ядра не выгружаются")),
                ];
                if let Some(note) = &device.note {
                    facts.push(("Примечание", note.clone()));
                }
                facts
            }
            None if device.state == State::NotNeeded => {
                vec![("Драйвер", String::from("Не нужен")), ("Почему", String::from("Устройство настроила прошивка"))]
            }
            None => {
                let mut facts = vec![
                    ("Драйвер", String::from("Нет")),
                    ("Устройство", display_name(device)),
                    ("Идентификатор", device.id.clone()),
                ];
                if let Some(subsystem) = &device.subsystem {
                    facts.push(("Подсистема", subsystem.clone()));
                }
                if let Some(note) = &device.note {
                    facts.push(("Примечание", note.clone()));
                }
                facts
            }
        }
    }

    /// Кнопки вкладки «Драйвер» для устройства.
    fn actions(&self, device: &Device) -> Vec<(Act, &'static str, Weight)> {
        let mut out = Vec::new();
        let switch = self.driver_switch(device);
        if !Self::package_side(device) {
            out.extend(switch);
            return out;
        }
        let package = self.drv.package(device).is_some();
        if by_program(device) {
            let newer = self.drv.offer(&device.id).is_some_and(|offer| offer.kind == "update");
            out.push((Act::Update, "Обновить драйвер", if newer { Weight::Primary } else { Weight::Normal }));
        } else {
            if self.verdict(device).busy {
                return out;
            }
            // 21.12: no open driver (BCM43142...) or not ported (b43) - the
            // non-free one. 23.12: the only thing to offer there, first.
            if self.offers_wl(device) {
                let armed = self.wl_armed == Some(self.selected);
                out.push((Act::Wl, if armed { "Принять и установить" } else { "Установить драйвер Broadcom" }, Weight::Primary));
                if armed {
                    out.push((Act::Cancel, "Отмена", Weight::Normal));
                    return out;
                }
            }
            if !pci_triple(device).is_some_and(|(v, d, s)| devnames::support::closed_only(v, d, s)) {
                out.push((Act::Find, "Найти драйвер", if out.is_empty() { Weight::Primary } else { Weight::Normal }));
                out.push((Act::Report, "Сообщить о нехватке", Weight::Normal));
            }
        }
        if package {
            let armed = self.remove_armed == Some(self.selected);
            out.push((Act::Remove, if armed { "Подтвердить удаление" } else { "Удалить пакет" }, Weight::Normal));
        }
        out.extend(switch);
        out
    }

    /// Кнопка «встроенный / Linux» (13.12): у карты PCI, которую называет
    /// установленный пакет-программа (драйвер-хост `ldhost`), если у неё есть
    /// встроенный драйвер или она уже отдана драйверу Linux в
    /// `/etc/drivers.cfg`.
    fn driver_switch(&self, device: &Device) -> Option<(Act, &'static str, Weight)> {
        if device.bus != Bus::Pci {
            return None;
        }
        let (vendor, model) = devnames::parse_id(&device.id)?;
        let subsystem = device.subsystem.as_deref().and_then(devnames::parse_id);
        let packaged = self
            .drv
            .packages
            .iter()
            .any(|package| package.has_program && package.drives.iter().any(|drive| drive.matches(vendor, model, subsystem)));
        if !packaged {
            return None;
        }
        if devnames::choice::wants_linux(&self.drv.choice, vendor, model) {
            return Some((Act::UseNative, "Использовать встроенный драйвер", Weight::Normal));
        }
        let builtin = device.driver.as_deref().is_some_and(|driver| driver != PROGRAM_DRIVER && !driver.ends_with("(linux)"));
        builtin.then_some((Act::UseLinux, "Использовать драйвер Linux", Weight::Normal))
    }

    fn action_rects(&self, ctx: Ctx, plan: &Plan, device: &Device) -> Vec<(Act, Rect, &'static str, Weight)> {
        let area = tab_area(ctx, plan);
        // 23.12: у устройства без драйвера кнопки - сразу под карточкой с
        // причиной, а не под таблицей сведений.
        let mut y = if Self::package_side(device) {
            area.y + verdict_height(ctx, area, &self.verdict(device)) as i32 + ctx.px(14) as i32
        } else {
            let step = line_h(ctx, Role::Body) + ctx.px(10) as i32;
            area.y + facts_rows(ctx, area, &self.driver_facts(device)) as i32 * step + ctx.px(6) as i32
        };
        let h = ctx.px(34);
        let mut x = area.x;
        let mut out: Vec<(Act, Rect, &'static str, Weight)> = Vec::new();
        for (act, label, weight) in self.actions(device) {
            let w = ctx.face(Role::Body).width(label) + ctx.px(36);
            if x > area.x && x + w as i32 > area.right() {
                x = area.x;
                y += (h + ctx.px(8)) as i32;
            }
            out.push((act, Rect::new(x, y, w, h), label, weight));
            x += (w + ctx.px(10)) as i32;
        }
        out
    }

    fn draw_driver_tab(&self, s: &mut Surface, ctx: Ctx, plan: &Plan, device: &Device) {
        let area = tab_area(ctx, plan);
        let facts = self.driver_facts(device);
        let rects = self.action_rects(ctx, plan, device);
        let bottom = if Self::package_side(device) {
            let verdict = self.verdict(device);
            let card = Rect::new(area.x, area.y, area.w, verdict_height(ctx, area, &verdict));
            draw_verdict(ctx, s, card, &verdict);
            let below = rects.last().map_or(card.bottom(), |(_, rect, ..)| rect.bottom()) + ctx.px(18) as i32;
            facts_table(ctx, s, area, below, &facts)
        } else {
            facts_table(ctx, s, area, area.y, &facts)
        };
        let mut spots = String::new();
        for (act, rect, label, weight) in &rects {
            paint::button(ctx, s, *rect, *weight, label, false);
            spots.push_str(&format!(
                "devmgr: button {} at {},{}\n",
                act.key(),
                rect.x + rect.w as i32 / 2,
                rect.y + rect.h as i32 / 2
            ));
        }
        if let Some(notice) = &self.notice {
            let y = rects.last().map_or(bottom, |(_, rect, ..)| rect.bottom()).max(bottom) + ctx.px(14) as i32;
            if y + ctx.px(46) as i32 <= area.bottom() {
                banner(ctx, s, Rect::new(area.x, y, area.w, area.bottom().saturating_sub(y) as u32), notice, Tone::Accent);
            }
        }
        let mut last = self.spots.borrow_mut();
        if *last != spots {
            for line in spots.lines() {
                println(line);
            }
            *last = spots;
        }
    }

    /// Строка журнала о драйвере выбранного устройства — когда она меняется.
    fn tell_driver(&mut self) {
        let Some(device) = self.devices.get(self.selected) else {
            return;
        };
        let package = self
            .drv
            .package(device)
            .map_or(String::from("no package"), |package| format!("package {} {}", package.name, package.version));
        let state = self.drv.served(device).map_or("-", |served| served.state.as_str());
        let line = format!(
            "devmgr: driver of {}: {} {}, {package} (drvd {state}){}{}",
            device.id,
            device.driver.as_deref().unwrap_or("-"),
            device.state.tag(),
            // 21.12, for the harness: what the page says besides.
            match pci_triple(device) {
                Some((vendor, model, subsystem)) if devnames::support::closed_only(vendor, model, subsystem) => {
                    ", no open driver"
                }
                _ if device_note(device).is_some() => ", open driver not ported",
                _ => "",
            },
            if self.drv.catalogue_time == 0 && !self.drv.online { ", catalogue waits for the network" } else { "" }
        );
        if line != self.told_driver {
            println(&line);
            self.told_driver = line;
        }
        if Self::package_side(device) {
            let title = self.verdict(device).title;
            if title != self.told_verdict {
                println(&format!("devmgr: verdict '{title}'"));
                self.told_verdict = title;
            }
        }
    }

    /// Нажата кнопка вкладки «Драйвер».
    fn act(&mut self, act: Act) {
        let Some(device) = self.devices.get(self.selected) else {
            return;
        };
        let id = device.id.clone();
        let name = display_name(device);
        let online = self.drv.online;
        let (what, place) = (device.what.clone(), device.place.clone());
        let refused = String::from("Служба drvd не принимает просьбы — она запущена?");
        match act {
            // 23.12: ход и итог - карточкой вкладки ([`Manager::verdict`]).
            Act::Find => {
                if ask_drvd("find", &id) {
                    println(&format!("devmgr: asked drvd to find a driver for {id}"));
                    if !online {
                        println("devmgr: no network: drvd looks at the installed packages and the medium, the catalogue waits for the network");
                    }
                    self.asked = Some((id, uptime_ms()));
                    self.notice = None;
                } else {
                    self.notice = Some(refused);
                }
            }
            Act::Update => {
                self.notice = Some(if ask_drvd("update", &id) {
                    println(&format!("devmgr: asked drvd to update the driver of {id}"));
                    String::from("Служба drvd ставит версию из каталога, если она новее установленной")
                } else {
                    refused
                });
            }
            Act::Remove => {
                let Some(package) = self.drv.package(device).map(|package| package.name.clone()) else {
                    return;
                };
                if self.remove_armed != Some(self.selected) {
                    self.remove_armed = Some(self.selected);
                    self.notice = Some(format!(
                        "Удалить пакет {package}? Устройство останется без драйвера, пока вы не нажмёте «Найти драйвер»"
                    ));
                    return;
                }
                self.remove_armed = None;
                self.notice = Some(if ask_drvd("remove", &package) {
                    println(&format!("devmgr: asked drvd to remove {package}"));
                    format!("Пакет {package} удаляется; служба не будет искать драйвер этому устройству сама")
                } else {
                    refused
                });
            }
            Act::UseLinux | Act::UseNative => {
                let linux = act == Act::UseLinux;
                self.notice = Some(if ask_drvd(if linux { "linux" } else { "native" }, &id) {
                    println(&format!("devmgr: asked drvd to use the {} driver for {id}", if linux { "linux" } else { "built-in" }));
                    String::from(if linux {
                        "Карта перейдёт на драйвер Linux. Изменения вступят в силу после перезагрузки"
                    } else {
                        "Карта вернётся на встроенный драйвер. Изменения вступят в силу после перезагрузки"
                    })
                } else {
                    refused
                });
            }
            Act::Wl => {
                if self.wl_armed != Some(self.selected) {
                    self.wl_armed = Some(self.selected);
                    println(&format!("devmgr: {id}: the licence of the non-free Broadcom wl shown"));
                    self.notice = None;
                    return;
                }
                self.wl_armed = None;
                let task = spawn(&format!("/bin/sysupdate components accept {WL_PACKAGE}"));
                println(&format!("devmgr: {id}: asked to accept the licence of {WL_PACKAGE} and install it (#{task})"));
                self.notice = Some(if task >= 0 {
                    String::from("Подтвердите согласие в окне системы")
                } else {
                    format!("sysupdate не запустился ({task})")
                });
            }
            Act::Cancel => {
                self.wl_armed = None;
                self.notice = None;
            }
            Act::Report => {
                // Отчёт видит человек: это его кнопка, и «Конфиденциальность»
                // здесь не спрашивается — так и у «Отправить отчёт сейчас».
                let line = format!("/bin/bugreport manual Нет драйвера для устройства {name} ({id}, {what}, PCI {place})");
                let task = spawn(&line);
                println(&format!("devmgr: reported the missing driver of {id} to the bug tracker (#{task})"));
                self.notice = Some(if task >= 0 {
                    String::from("Отчёт о нехватке драйвера уходит в баг-трекер; профиль оборудования прилагается")
                } else {
                    format!("bugreport не запустился ({task})")
                });
            }
        }
    }

    // -----------------------------------------------------------------------
    // Отрисовка
    // -----------------------------------------------------------------------

    fn draw_toolbar(&self, s: &mut Surface, ctx: Ctx, plan: &Plan) {
        let p = ctx.palette;
        let bar = kit::toolbar(ctx, s, plan.toolbar);
        tool_button(bar, s, plan.refresh, Fi::Refresh, "Обновить");
        // Переключатель вида — две половины одной пилюли.
        let both = Rect::new(plan.by_type.x, plan.by_type.y, plan.by_type.w + plan.by_bus.w, plan.by_type.h);
        paint::sunk(bar, s, both, ctx.px(6));
        for (rect, label, on) in [(plan.by_type, "По типу", self.view == View::ByType), (plan.by_bus, "По шине", self.view == View::ByBus)] {
            if on {
                let inner = Rect::new(rect.x + 3, rect.y + 3, rect.w - 6, rect.h - 6);
                draw::rounded(s, inner, ctx.px(5), bar.flat(p.btn), 255);
                draw::rounded_stroke(s, inner, ctx.px(5), p.accedge, 255);
            }
            paint::text_centered(bar, s, Role::Body, rect, label, if on { p.ink } else { p.ink3 });
        }
        let field = plan.search;
        paint::sunk(bar, s, field, ctx.px(6));
        if self.searching {
            draw::rounded_stroke(s, field, ctx.px(6), p.acc, 255);
        }
        let g = ctx.px(16);
        iconset::draw(s, Fi::Search, field.x + ctx.px(10) as i32, field.y + (field.h - g) as i32 / 2, g, p.ink4, 255);
        let tx = field.x + ctx.px(34) as i32;
        let room = (field.right() - tx - ctx.px(8) as i32).max(0) as u32;
        if self.query.is_empty() && !self.searching {
            paint::text_clipped(bar, s, Role::Body, tx, paint::baseline(ctx, Role::Body, field), room, "Поиск устройства", p.ink5);
        } else {
            paint::text_clipped(bar, s, Role::Body, tx, paint::baseline(ctx, Role::Body, field), room, &self.query, p.ink);
            if self.searching {
                let w = ctx.face(Role::Body).width(&self.query).min(room);
                s.fill(Rect::new(tx + w as i32 + 1, field.y + ctx.px(8) as i32, ctx.px(2), field.h.saturating_sub(ctx.px(16))), p.acc);
            }
        }
    }

    fn draw_left(&self, s: &mut Surface, ctx: Ctx, plan: &Plan) {
        let p = ctx.palette;
        // ── Дерево ──────────────────────────────────────────────────────────
        // Первым (20.11): строки едут по точкам, и край строки, ушедшей вверх,
        // закрывают пилюли, нарисованные поверх.
        let rows = self.rows();
        let (view, content, row_h) = self.tree_view(ctx, plan);
        self.scroll.sync(view.h, content, row_h);
        let at = self.scroll.offset();
        let g = ctx.px(18);
        for index in self.scroll.rows(view.h, row_h, rows.len()) {
            let row = &rows[index];
            let rect = Rect::new(plan.tree.x + ctx.px(8) as i32, view.y + (index as u32 * row_h) as i32 - at, plan.tree.w.saturating_sub(ctx.px(16)), row_h);
            let mid = rect.y + (rect.h - g) as i32 / 2;
            match *row {
                Row::Root(count) => {
                    let x = rect.x + ctx.px(6) as i32;
                    iconset::draw(s, Fi::Laptop, x, mid, g, p.ink2, 255);
                    let w = paint::text(ctx, s, Role::Strong, x + (g + ctx.px(10)) as i32, paint::baseline(ctx, Role::Strong, rect), &self.hostname, p.ink);
                    paint::text(ctx, s, Role::Body, x + (g + ctx.px(18)) as i32 + w as i32, paint::baseline(ctx, Role::Body, rect), &format!("({count})"), p.ink4);
                }
                Row::Group(group, count) => {
                    let collapsed = self.collapsed.contains(&(self.view, group));
                    let x = rect.x + ctx.px(14) as i32;
                    let chevron = if collapsed { Fi::ChevronRight } else { Fi::ChevronDown };
                    iconset::draw(s, chevron, x, rect.y + (rect.h - ctx.px(14)) as i32 / 2, ctx.px(14), p.ink4, 255);
                    let (title, icon) = self.group_title(group);
                    iconset::draw(s, icon, x + ctx.px(22) as i32, mid, g, p.ink2, 255);
                    let tx = x + ctx.px(22) as i32 + (g + ctx.px(8)) as i32;
                    paint::text_clipped(ctx, s, Role::Body, tx, paint::baseline(ctx, Role::Body, rect), (rect.right() - tx - ctx.px(36) as i32).max(0) as u32, title, p.ink);
                    paint::text_right(ctx, s, Role::MonoSmall, rect.right() - ctx.px(8) as i32, paint::baseline(ctx, Role::MonoSmall, rect), &format!("{count}"), p.ink4);
                }
                Row::Device(index) => {
                    let device = &self.devices[index];
                    let selected = index == self.selected;
                    if selected {
                        draw::rounded(s, rect, ctx.px(5), ctx.flat(p.acctint), 255);
                    }
                    let x = rect.x + ctx.px(36) as i32;
                    let warn = device.state == State::Missing;
                    let tint = if warn { p.warn } else { p.ink2 };
                    iconset::draw(s, device.icon(), x, mid, g, tint, 255);
                    let tx = x + (g + ctx.px(8)) as i32;
                    let room = (rect.right() - tx - ctx.px(30) as i32).max(0) as u32;
                    paint::text_clipped(ctx, s, Role::Body, tx, paint::baseline(ctx, Role::Body, rect), room, &display_name(device), if warn { p.warn } else { p.ink });
                    if warn {
                        iconset::draw(s, Fi::Warning, rect.right() - ctx.px(24) as i32, mid, g, p.warn, 255);
                    }
                }
            }
        }
        if rows.len() <= 1 {
            let rect = Rect::new(plan.tree.x + ctx.px(20) as i32, plan.tree.y + ctx.px(6) as i32 + row_h as i32, plan.tree.w, row_h);
            let text = if self.devices.is_empty() { "Перепись пуста — ядро не ответило" } else { "Ничего не подходит под фильтр" };
            paint::text(ctx, s, Role::Body, rect.x, paint::baseline(ctx, Role::Body, rect), text, p.ink4);
        }
        // Под деревом — журнал (рисуется следом и закрывает низ), над ним —
        // пилюли: место под них заливается заново.
        let top = Rect::new(plan.left.x, plan.left.y, plan.left.w.saturating_sub(1), (view.y - plan.left.y).max(0) as u32);
        s.fill(top, mini_ui::theme::window_bg());
        draw::vline(s, plan.left.right() - 1, plan.left.y, plan.left.h, p.line.color, p.line.alpha);
        // ── Пилюли-фильтры ──────────────────────────────────────────────────
        for (filter, rect) in Filter::ALL.into_iter().zip(&plan.chips) {
            let count = self.devices.iter().filter(|device| filter.passes(device)).count();
            let on = filter == self.filter;
            let r = rect.h / 2;
            if on {
                draw::rounded(s, *rect, r, ctx.flat(p.acctint), 255);
                draw::rounded_stroke(s, *rect, r, p.accedge, 255);
            } else {
                draw::rounded_stroke(s, *rect, r, p.line3.color, p.line3.alpha);
            }
            let dot = match filter {
                Filter::All => p.ink4,
                Filter::Working => p.ok,
                Filter::Attention => p.warn,
                Filter::Quiet => p.ink5,
            };
            draw::circle(s, rect.x + ctx.px(12) as i32, rect.y + rect.h as i32 / 2, ctx.px(3), dot, 255);
            let tx = rect.x + ctx.px(22) as i32;
            let w = paint::text(ctx, s, Role::Caption, tx, paint::baseline(ctx, Role::Caption, *rect), filter.title(), if on { p.ink } else { p.ink2 });
            paint::text(ctx, s, Role::MonoSmall, tx + w as i32 + ctx.px(6) as i32, paint::baseline(ctx, Role::MonoSmall, *rect), &format!("{count}"), p.ink4);
        }
        draw::hline(s, plan.tree.x, plan.tree.y - 1, plan.tree.w.saturating_sub(1), p.line.color, p.line.alpha);
        if let Some(bar) = self.bar(ctx, plan) {
            bar.draw(ctx, s, &self.scroll);
        }
    }

    fn draw_right(&self, s: &mut Surface, ctx: Ctx, plan: &Plan) {
        let p = ctx.palette;
        let Some(device) = self.devices.get(self.selected) else {
            return;
        };
        let pad = ctx.px(20) as i32;
        // ── Карточка ────────────────────────────────────────────────────────
        let tile = Rect::new(plan.right.x + pad, plan.right.y + ctx.px(18) as i32, ctx.px(48), ctx.px(48));
        draw::rounded(s, tile, ctx.px(10), ctx.flat(p.btn), 255);
        draw::rounded_stroke(s, tile, ctx.px(10), p.btnline.color, p.btnline.alpha);
        let g = ctx.px(26);
        iconset::draw(s, device.icon(), tile.x + (tile.w - g) as i32 / 2, tile.y + (tile.h - g) as i32 / 2, g, p.ink, 255);
        let pill_label = device.state.title();
        let pill_w = ctx.face(Role::Caption).width(pill_label) + ctx.px(34);
        let pill = Rect::new(plan.right.right() - pad - pill_w as i32, tile.y + ctx.px(10) as i32, pill_w, ctx.px(26));
        let (fill, edge, ink) = match device.state.tone() {
            Tone::Ok => (p.okbg, p.okline, p.ok_ink),
            Tone::Warn => (p.warnbg, p.warnline, p.warn),
            Tone::Accent => (p.acctint, p.accedge, p.acc_ink),
            _ => (p.ghost, p.line3.color, p.ink3),
        };
        draw::rounded(s, pill, pill.h / 2, ctx.flat(fill), 255);
        draw::rounded_stroke(s, pill, pill.h / 2, edge, 255);
        draw::circle(s, pill.x + ctx.px(13) as i32, pill.y + pill.h as i32 / 2, ctx.px(3), ink, 255);
        paint::text(ctx, s, Role::Caption, pill.x + ctx.px(22) as i32, paint::baseline(ctx, Role::Caption, pill), pill_label, ink);
        let tx = tile.right() + ctx.px(16) as i32;
        let room = (pill.x - tx - ctx.px(12) as i32).max(0) as u32;
        paint::text_clipped(ctx, s, Role::Heading, tx, tile.y, room, &display_name(device), p.ink);
        paint::text_clipped(ctx, s, Role::Mono, tx, tile.y + line_h(ctx, Role::Heading) + ctx.px(2) as i32, room, &device.location().replace(" · ", "  ·  "), p.ink4);

        // ── Вкладки ─────────────────────────────────────────────────────────
        let line_y = plan.tabs.first().map_or(plan.detail.y, |rect| rect.bottom()) - 1;
        draw::hline(s, plan.right.x, line_y, plan.right.w, p.line.color, p.line.alpha);
        for (tab, rect) in Tab::ALL.into_iter().zip(&plan.tabs) {
            let on = tab == self.tab;
            paint::text_centered(ctx, s, Role::Body, *rect, tab.title(), if on { p.ink } else { p.ink3 });
            if on {
                s.fill(Rect::new(rect.x + ctx.px(6) as i32, rect.bottom() - ctx.px(2) as i32, rect.w.saturating_sub(ctx.px(12)), ctx.px(2)), p.acc);
            }
        }

        // ── Содержимое вкладки ──────────────────────────────────────────────
        let area = Rect::new(plan.detail.x + pad, plan.detail.y + ctx.px(18) as i32, plan.detail.w.saturating_sub(pad as u32 * 2), plan.detail.h.saturating_sub(ctx.px(18)));
        match self.tab {
            Tab::General => {
                let (text, tone) = match device.state {
                    State::Active => (String::from("Устройство работает нормально."), Tone::Ok),
                    State::Idle => (format!("Драйвер {} есть в ядре, но этим устройством не занят.", device.driver.as_deref().unwrap_or("—")), Tone::Accent),
                    State::Missing => (String::from("Нет драйвера. Что делать - на вкладке «Драйвер»."), Tone::Warn),
                    State::NotNeeded => (String::from("Устройство настраивает прошивка — драйвер не нужен."), Tone::Muted),
                    State::Firmware => (
                        format!("Драйвер {} встроен в ядро, но прошивки для устройства нет — её ставит служба drvd пакетом.", device.driver.as_deref().unwrap_or("—")),
                        Tone::Warn,
                    ),
                    State::Failed => (
                        format!(
                            "Драйвер {} взял устройство, но запустить не смог: {}. Подробности — команда «wifi log» в терминале.",
                            device.driver.as_deref().unwrap_or("—"),
                            device.note.as_deref().unwrap_or("причина в журнале")
                        ),
                        Tone::Warn,
                    ),
                };
                let mut y = banner(ctx, s, area, &text, tone);
                let kind = device.kind().title();
                let facts = [
                    ("Тип", kind.to_string()),
                    ("Шина", device.bus.long().to_string()),
                    ("Расположение", device.location()),
                    ("Источник", self.source_of(device)),
                    ("Состояние", device.state.title().to_string()),
                ];
                y = facts_table(ctx, s, area, y, &facts);
                let _ = y;
            }
            Tab::Driver => self.draw_driver_tab(s, ctx, plan, device),
            Tab::Resources => {
                let mut facts: Vec<(&str, String)> = Vec::new();
                match device.bus {
                    Bus::Pci => {
                        facts.push(("Прерывание", device.signal.clone().unwrap_or_else(|| String::from("—"))));
                        facts.push(("Адрес на шине", device.place.clone()));
                    }
                    Bus::Usb => facts.push(("Порт", device.place.clone())),
                    Bus::Disk => facts.push(("Объём", device.id.clone())),
                    Bus::Sys => facts.push(("Сведения", device.id.clone())),
                    Bus::Input => facts.push(("Подключение", device.place.clone())),
                }
                facts_table(ctx, s, area, area.y, &facts);
            }
            Tab::Details => {
                let facts = [
                    ("Идентификатор", device.id.clone()),
                    ("Класс", device.what.clone()),
                    ("Шина", device.bus.tag().to_string()),
                    ("Место", device.place.clone()),
                    ("Строка переписи", device.log_line().trim_start_matches("devmgr: ").to_string()),
                ];
                facts_table(ctx, s, area, area.y, &facts);
            }
            Tab::Events => match &self.events {
                Some((_, Ok(lines))) if lines.is_empty() => {
                    paint::text(ctx, s, Role::Body, area.x, area.y, "В журнале ядра о нём ничего нет.", p.ink4);
                }
                Some((_, Ok(lines))) => log_lines(ctx, s, area, lines, lines.len().saturating_sub(1)),
                Some((_, Err(error))) => {
                    paint::text_clipped(ctx, s, Role::Body, area.x, area.y, area.w, error, p.ink3);
                }
                None => {}
            },
        }
    }

    fn draw_drawer(&self, s: &mut Surface, ctx: Ctx, plan: &Plan) {
        let p = ctx.palette;
        let fill = ctx.flat(p.panel);
        s.fill(plan.drawer, fill);
        draw::hline(s, plan.drawer.x, plan.drawer.y, plan.drawer.w, p.line.color, p.line.alpha);
        let head = Rect::new(plan.drawer.x, plan.drawer.y, plan.drawer.w, ctx.px(DRAWER_HEAD_H));
        let g = ctx.px(14);
        iconset::draw(s, if self.drawer { Fi::ChevronDown } else { Fi::ChevronUp }, head.x + ctx.px(14) as i32, head.y + (head.h - g) as i32 / 2, g, p.ink3, 255);
        let tx = head.x + ctx.px(38) as i32;
        let w = paint::text(ctx, s, Role::Body, tx, paint::baseline(ctx, Role::Body, head), "Журнал ядра", p.ink);
        let count = self.log.as_ref().map_or(0, Vec::len);
        paint::text(ctx, s, Role::MonoSmall, tx + w as i32 + ctx.px(10) as i32, paint::baseline(ctx, Role::MonoSmall, head), &format!("{count}"), p.ink4);
        if !self.drawer {
            return;
        }
        let area = Rect::new(plan.drawer.x + ctx.px(14) as i32, head.bottom() + ctx.px(2) as i32, plan.drawer.w.saturating_sub(ctx.px(28)), plan.drawer.h.saturating_sub(head.h + ctx.px(6)));
        match &self.log {
            Ok(lines) => log_lines(ctx.on(fill), s, area, lines, lines.len().saturating_sub(1)),
            Err(error) => {
                paint::text_clipped(ctx, s, Role::Caption, area.x, area.y + ctx.px(4) as i32, area.w, error, p.ink4);
            }
        }
    }
}

impl App for Manager {
    /// The name for the person; the harness aims by the Latin one.
    fn title(&self) -> Option<String> {
        Some(String::from("Device Manager\u{1f}Диспетчер устройств"))
    }

    /// Smallest window (24.11, WM SDK): the toolbar, the device tree with
    /// names and the card of the chosen device with its tabs.
    fn size_limits(&self) -> app::SizeLimits {
        app::SizeLimits::min(640, 420)
    }

    fn key(&mut self, code: u32) -> bool {
        if self.searching {
            match code {
                ESCAPE => {
                    self.searching = false;
                    self.query.clear();
                }
                ENTER => self.searching = false,
                BACKSPACE => {
                    self.query.pop();
                }
                WIN_KEY_UP => self.step(-1),
                WIN_KEY_DOWN => self.step(1),
                code if code < 0x0100_0000 => {
                    if let Some(ch) = char::from_u32(code).filter(|ch| !ch.is_control()) {
                        if self.query.len() < 32 {
                            self.query.push(ch);
                        }
                    }
                }
                _ => return false,
            }
            if let Some(first) = self.order().first().copied() {
                if !self.order().contains(&self.selected) {
                    self.select(first);
                }
            }
            return true;
        }
        match code {
            WIN_KEY_UP => self.step(-1),
            WIN_KEY_DOWN => self.step(1),
            WIN_KEY_PAGE_UP => self.step(-10),
            WIN_KEY_PAGE_DOWN => self.step(10),
            WIN_KEY_HOME => self.step(isize::MIN / 2),
            WIN_KEY_END => self.step(isize::MAX / 2),
            WIN_KEY_LEFT => self.set_tab(Tab::ALL[self.tab.index().saturating_sub(1)]),
            WIN_KEY_RIGHT | TAB => self.set_tab(Tab::ALL[(self.tab.index() + 1) % Tab::ALL.len()]),
            REFRESH => {
                if ask_drvd("scan", "") {
                    println("devmgr: asked drvd to look at the bus again");
                }
                self.refresh();
                self.read_log();
                if self.tab == Tab::Events {
                    self.read_events();
                }
            }
            VIEW => self.view = if self.view == View::ByType { View::ByBus } else { View::ByType },
            LOG => self.drawer = !self.drawer,
            FIND => self.searching = true,
            ESCAPE => {
                self.query.clear();
                self.filter = Filter::All;
            }
            _ => return false,
        }
        true
    }

    fn click(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let plan = Plan::new(ctx, area, self.drawer);
        self.searching = false;
        if plan.refresh.contains(x, y) {
            // Как «Обновить конфигурацию оборудования» Windows: служба `drvd`
            // обходит шину заново и ищет драйверы новым устройствам.
            if ask_drvd("scan", "") {
                println("devmgr: asked drvd to look at the bus again");
            }
            self.refresh();
            self.read_log();
            return true;
        }
        if plan.by_type.contains(x, y) {
            self.view = View::ByType;
            return true;
        }
        if plan.by_bus.contains(x, y) {
            self.view = View::ByBus;
            return true;
        }
        if plan.search.contains(x, y) {
            self.searching = true;
            return true;
        }
        for (filter, rect) in Filter::ALL.into_iter().zip(&plan.chips) {
            if rect.contains(x, y) {
                self.filter = filter;
                if let Some(first) = self.order().first().copied() {
                    if !self.order().contains(&self.selected) {
                        self.select(first);
                    }
                }
                return true;
            }
        }
        for (tab, rect) in Tab::ALL.into_iter().zip(&plan.tabs) {
            if rect.contains(x, y) {
                self.set_tab(tab);
                return true;
            }
        }
        // Кнопки вкладки «Драйвер» (03.12).
        if self.tab == Tab::Driver {
            let hit = self.devices.get(self.selected).and_then(|device| {
                self.action_rects(ctx, &plan, device)
                    .into_iter()
                    .find(|(_, rect, ..)| rect.contains(x, y))
                    .map(|(act, ..)| act)
            });
            if let Some(act) = hit {
                self.act(act);
                return true;
            }
        }
        let head = Rect::new(plan.drawer.x, plan.drawer.y, plan.drawer.w, ctx.px(DRAWER_HEAD_H));
        if head.contains(x, y) {
            self.drawer = !self.drawer;
            return true;
        }
        // Полоса прокрутки дерева (20.11): бегунок тянут, по дорожке листают.
        if let Some(bar) = self.bar(ctx, &plan).filter(|bar| bar.contains(x, y)) {
            bar.press(&self.scroll, x, y);
            return true;
        }
        if plan.tree.contains(x, y) {
            let rows = self.rows();
            let (view, _, row_h) = self.tree_view(ctx, &plan);
            let at = self.scroll.row_at(y.max(view.y), view.y, row_h).unwrap_or(0);
            match rows.get(at) {
                Some(Row::Device(index)) => {
                    self.select(*index);
                    self.scroll.follow(at);
                }
                Some(Row::Group(group, _)) => {
                    let key = (self.view, *group);
                    if let Some(at) = self.collapsed.iter().position(|other| *other == key) {
                        self.collapsed.remove(at);
                    } else {
                        self.collapsed.push(key);
                    }
                }
                _ => return false,
            }
            return true;
        }
        false
    }

    /// Колесо двигает вид дерева, а не выбор (20.11, как в Windows).
    fn wheel_at(&mut self, area: Rect, ctx: Ctx, clicks: i32) -> bool {
        let plan = Plan::new(ctx, area, self.drawer);
        let (view, content, row_h) = self.tree_view(ctx, &plan);
        self.scroll.wheel(clicks, view.h, content, row_h)
    }

    fn drag(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let plan = Plan::new(ctx, area, self.drawer);
        self.bar(ctx, &plan).is_some_and(|bar| bar.drag(&self.scroll, x, y))
    }

    fn release(&mut self, _area: Rect, _ctx: Ctx, _x: i32, _y: i32) -> bool {
        self.scroll.release()
    }

    fn hover(&mut self, area: Rect, ctx: Ctx, x: i32, y: i32) -> bool {
        let plan = Plan::new(ctx, area, self.drawer);
        let bar = self.bar(ctx, &plan);
        self.scroll.hover(bar.as_ref(), x, y)
    }

    fn leave(&mut self) -> bool {
        self.scroll.hover(None, 0, 0)
    }

    /// Поиск драйвера идёт (23.12): ход и ответ службы видны сразу, а не раз в
    /// три секунды. Вне поиска - ничего не читается.
    fn step(&mut self) -> bool {
        let busy = self.tab == Tab::Driver && self.devices.get(self.selected).is_some_and(|device| Self::package_side(device) && self.verdict(device).busy);
        if !busy && self.asked.is_none() {
            return false;
        }
        let now = uptime_ms();
        if now.saturating_sub(self.looked) < 400 {
            return false;
        }
        self.looked = now;
        let was = self.drv.progress;
        self.refresh();
        if self.drv.progress != was {
            if let Some((done, total)) = self.drv.progress.filter(|(_, total)| *total > 0) {
                println(&format!("devmgr: driver download {done} of {total}"));
            }
        }
        if let Some((id, when)) = &self.asked {
            // Ответа нет две минуты - служба занята или не идёт: карточка
            // показывает то, что известно, а не вечный поиск.
            let answered = self.drv.answers.iter().any(|(have, at)| have == id && at >= when);
            if answered || now.saturating_sub(*when) > 120_000 && self.drv.progress.is_none() {
                println(&format!("devmgr: search for {id} {}", if answered { "answered" } else { "timed out" }));
                self.asked = None;
                self.tell_driver();
            }
        }
        true
    }

    fn tick(&mut self, _info: &SysInfo) -> bool {
        self.refresh();
        true
    }

    fn quits_on_q(&self) -> bool {
        !self.searching
    }

    fn draw(&self, s: &mut Surface, area: Rect, ctx: Ctx) {
        s.fill(area, mini_ui::theme::window_bg());
        let plan = Plan::new(ctx, area, self.drawer);
        self.draw_toolbar(s, ctx, &plan);
        self.draw_left(s, ctx, &plan);
        self.draw_right(s, ctx, &plan);
        self.draw_drawer(s, ctx, &plan);

        let total = self.devices.len();
        let attention = self.devices.iter().filter(|device| matches!(device.state, State::Missing)).count();
        // Строка состояния единого вида (20.11).
        let shown = self.order().len();
        // 11.12: how many drivers at work were not written here but taken from Linux.
        let mut linux: Vec<&str> =
            self.devices.iter().filter(|device| device.through_linux()).filter_map(|device| device.driver.as_deref()).collect();
        linux.sort_unstable();
        linux.dedup();
        let parts = [
            format!("Устройств: {total}"),
            format!("Показано: {shown}"),
            format!("Без драйвера: {attention}"),
            format!("Через Linux: {} {}", linux.len(), drivers_word(linux.len())),
        ];
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let right = match self.devices.get(self.selected) {
            Some(device) => format!("{} · {}", device.id, device.location()),
            None => String::from("R — обновить    V — вид    / — поиск"),
        };
        kit::status_line(ctx, s, plan.status, &parts, &right, 0);
    }
}

// ---------------------------------------------------------------------------
// Кирпичи
// ---------------------------------------------------------------------------

fn line_h(ctx: Ctx, role: Role) -> i32 {
    i32::from(ctx.face(role).line)
}

fn tool_button(ctx: Ctx, s: &mut Surface, rect: Rect, icon: Fi, label: &str) {
    let p = ctx.palette;
    paint::button(ctx, s, rect, Weight::Ghost, "", false);
    let g = ctx.px(16);
    let x = rect.x + ctx.px(12) as i32;
    iconset::draw(s, icon, x, rect.y + (rect.h - g) as i32 / 2, g, p.ink2, 255);
    paint::text(ctx, s, Role::Body, x + (g + ctx.px(8)) as i32, paint::baseline(ctx, Role::Body, rect), label, p.ink);
}

/// Плашка состояния — зелёная «работает нормально», жёлтая «нет драйвера».
fn banner(ctx: Ctx, s: &mut Surface, area: Rect, text: &str, tone: Tone) -> i32 {
    let p = ctx.palette;
    let rect = Rect::new(area.x, area.y, area.w, ctx.px(46));
    let (fill, edge, ink, icon) = match tone {
        Tone::Ok => (p.okbg, p.okline, p.ok_ink, Fi::Check),
        Tone::Warn => (p.warnbg, p.warnline, p.warn, Fi::Warning),
        Tone::Accent => (p.acctint, p.accedge, p.acc_ink, Fi::Info),
        _ => (p.ghost, p.line3.color, p.ink3, Fi::Info),
    };
    draw::rounded(s, rect, ctx.px(8), ctx.flat(fill), 255);
    draw::rounded_stroke(s, rect, ctx.px(8), edge, 255);
    let g = ctx.px(18);
    iconset::draw(s, icon, rect.x + ctx.px(16) as i32, rect.y + (rect.h - g) as i32 / 2, g, ink, 255);
    let tx = rect.x + ctx.px(46) as i32;
    paint::text_clipped(ctx, s, Role::Body, tx, paint::baseline(ctx, Role::Body, rect), (rect.right() - tx - ctx.px(10) as i32).max(0) as u32, text, p.ink);
    rect.bottom() + ctx.px(20) as i32
}

/// Строки текста карточки: до восьми, по словам.
fn verdict_lines(ctx: Ctx, area: Rect, verdict: &Verdict) -> Vec<String> {
    if verdict.text.is_empty() {
        return Vec::new();
    }
    wrap_text(ctx, &verdict.text, area.w.saturating_sub(ctx.px(60)), 8)
}

fn verdict_height(ctx: Ctx, area: Rect, verdict: &Verdict) -> u32 {
    let lines = verdict_lines(ctx, area, verdict).len() as u32;
    let body = lines * (line_h(ctx, Role::Body) as u32 + ctx.px(4));
    let bar = if verdict.progress.is_some() { ctx.px(18) } else { 0 };
    ctx.px(28) + line_h(ctx, Role::Strong) as u32 + if lines > 0 { ctx.px(4) } else { 0 } + body + bar
}

/// Карточка [`Verdict`]: значок, заголовок, текст, полоса хода.
fn draw_verdict(ctx: Ctx, s: &mut Surface, card: Rect, verdict: &Verdict) {
    let p = ctx.palette;
    let (fill, edge, ink, icon) = match verdict.tone {
        Tone::Ok => (p.okbg, p.okline, p.ok_ink, Fi::Check),
        Tone::Warn => (p.warnbg, p.warnline, p.warn, Fi::Warning),
        Tone::Accent => (p.acctint, p.accedge, p.acc_ink, if verdict.busy { Fi::Search } else { Fi::Info }),
        _ => (p.ghost, p.line3.color, p.ink3, Fi::Info),
    };
    draw::rounded(s, card, ctx.px(8), ctx.flat(fill), 255);
    draw::rounded_stroke(s, card, ctx.px(8), edge, 255);
    let g = ctx.px(18);
    let mut y = card.y + ctx.px(14) as i32;
    iconset::draw(s, icon, card.x + ctx.px(14) as i32, y, g, ink, 255);
    let tx = card.x + ctx.px(44) as i32;
    let room = card.w.saturating_sub(ctx.px(56));
    paint::text_clipped(ctx, s, Role::Strong, tx, y, room, &verdict.title, p.ink);
    y += line_h(ctx, Role::Strong) + ctx.px(4) as i32;
    for line in verdict_lines(ctx, card, verdict) {
        paint::text_clipped(ctx, s, Role::Body, tx, y, room, &line, p.ink2);
        y += line_h(ctx, Role::Body) + ctx.px(4) as i32;
    }
    if let Some((done, total)) = verdict.progress {
        let bar = Rect::new(tx, y + ctx.px(6) as i32, room, ctx.px(6));
        // Размер неизвестен - пустая дорожка: дело идёт, доли нет.
        let permille = if total == 0 { 0 } else { (done.min(total) * 1000 / total) as u32 };
        paint::progress(ctx, s, bar, permille, 1000, Tone::Accent);
    }
}

/// Пары «подпись — значение» в две колонки.
fn facts_table(ctx: Ctx, s: &mut Surface, area: Rect, y: i32, facts: &[(&str, String)]) -> i32 {
    let p = ctx.palette;
    let label_w = facts_label_w(ctx, area);
    let step = line_h(ctx, Role::Body) + ctx.px(10) as i32;
    let mut y = y;
    for (label, value) in facts {
        if y + step > area.bottom() {
            break;
        }
        paint::text_clipped(ctx, s, Role::Body, area.x, y, label_w, label, p.ink3);
        // 21.12: a long value (why BCM43142 has no driver, what drvd does)
        // goes on to the next lines instead of ending in an ellipsis.
        for line in wrap_value(ctx, value, area.w.saturating_sub(label_w)) {
            if y + step > area.bottom() {
                break;
            }
            paint::text_clipped(ctx, s, Role::Body, area.x + label_w as i32, y, area.w.saturating_sub(label_w), &line, p.ink);
            y += step;
        }
    }
    y
}

fn facts_label_w(ctx: Ctx, area: Rect) -> u32 {
    (area.w * 2 / 5).min(ctx.px(230))
}

/// How many lines [`facts_table`] takes for `facts` (the buttons go below).
fn facts_rows(ctx: Ctx, area: Rect, facts: &[(&str, String)]) -> usize {
    let width = area.w.saturating_sub(facts_label_w(ctx, area));
    facts.iter().map(|(_, value)| wrap_value(ctx, value, width).len()).sum()
}

/// A value of the table in lines no wider than `width`, by words; at most
/// four lines (the last one is clipped).
fn wrap_value(ctx: Ctx, text: &str, width: u32) -> Vec<String> {
    wrap_text(ctx, text, width, 4)
}

/// `text` in at most `most` lines no wider than `width`, by words.
fn wrap_text(ctx: Ctx, text: &str, width: u32, most: usize) -> Vec<String> {
    let face = ctx.face(Role::Body);
    if width == 0 || face.width(text) <= width {
        return vec![text.to_string()];
    }
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
        if !line.is_empty() && face.width(&candidate) > width {
            lines.push(core::mem::take(&mut line));
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.len() > most {
        let rest = lines[most - 1..].join(" ");
        lines.truncate(most - 1);
        lines.push(rest);
    }
    lines
}

/// Строки журнала ядра: время, тег цветом акцента, текст. Последняя видна.
fn log_lines(ctx: Ctx, s: &mut Surface, area: Rect, lines: &[String], last: usize) {
    let p = ctx.palette;
    let step = line_h(ctx, Role::Mono) + ctx.px(3) as i32;
    let shown = (area.h as i32 / step).max(1) as usize;
    let first = (last + 1).saturating_sub(shown);
    for (offset, line) in lines.iter().skip(first).take(shown).enumerate() {
        let y = area.y + offset as i32 * step;
        let trimmed = line.trim_start();
        let (tag, rest) = match trimmed.split_once(" : ") {
            Some((tag, rest)) if tag.len() <= 14 => (tag.trim_end(), rest),
            _ => ("", trimmed),
        };
        if tag.is_empty() {
            paint::text_clipped(ctx, s, Role::Mono, area.x, y, area.w, rest, p.ink3);
        } else {
            let tag_w = ctx.px(110).min(area.w / 3);
            paint::text_clipped(ctx, s, Role::Mono, area.x, y, tag_w, tag, p.acc_ink);
            paint::text_clipped(ctx, s, Role::Mono, area.x + tag_w as i32, y, area.w.saturating_sub(tag_w), &format!(": {rest}"), p.ink2);
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn _start(_argc: usize, _argv: *const *const u8) -> ! {
    let info = app::start(&SPEC);
    let size = app::window_size(&info, app::size::DEVMGR);
    let screen_h = info.screen_h;
    app::run(&SPEC, &info, size, move |_, _| Manager::new(screen_h))
}
