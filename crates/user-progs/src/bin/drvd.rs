// Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
// Этот файл является частью FreeOpenSourceSystemAI.
// Программа распространяется на условиях GNU General Public License v3.

//! `drvd` — служба, которая находит драйвер устройству, которого ядро не знает
//! (веха «драйверы по VID:PID», часть Д3; с 03.12 — горячее подключение,
//! перезапуск упавшего драйвера, память отказов каталога, просьбы человека).
//!
//! ```text
//!   drvd                    служба init: проход по шине при загрузке, затем
//!                           запуск наблюдателя (`drvd watch`) и выход с нулём
//!   drvd watch              наблюдатель: новые устройства, упавшие драйверы,
//!                           просьбы, каталог драйверов в сети
//!   drvd scan               попросить наблюдателя обойти шину сейчас
//!   drvd find vvvv:dddd     найти драйвер устройству сейчас (мимо памяти
//!                           отказов и мимо «человек его удалил»)
//!   drvd update vvvv:dddd   поставить версию из каталога вместо установленной
//!   drvd remove <пакет>     убрать пакет-драйвер; устройству больше не искать
//!   drvd check              обновить каталог драйверов из сети сейчас
//!   drvd status             что служба знает (файл /var/lib/drvd/status)
//!   drvd which vvvv:dddd    какой пакет обслужил бы устройство: установленный,
//!                           на носителе, в каталоге на диске (без самого
//!                           устройства — проверка выбора пакета)
//! ```
//!
//! # Где ищется драйвер
//!
//! 1. Среди установленных пакетов (`/var/lib/pkg`) — тот, что называет
//!    устройство в поле `drives`; запускается его программа (поле `driver`)
//!    с двумя аргументами: `vendor:device` и место на шине.
//! 2. Пакет на носителе, который его называет: ставит обычный `pkg install`
//!    (подпись, права и файлы проверяет установщик, а не служба). Носитель -
//!    `/media` установленной системы и (13.12) сам носитель Live: `FREEOS/PKG`
//!    в `/iso-usb*` (ISO на флешке, Ventoy), `/iso*`, `/usb*`
//!    (`user_progs::medium`); из одинаковых пакетов - новее версия. Носитель,
//!    пришедший после загрузки (флешка смонтировалась позже прохода),
//!    наблюдатель замечает по списку файлов и смотрит в него снова.
//! 3. Репозиторий (Д4): `sysupdate driver vvvv:dddd` проверяет подпись
//!    каталога драйверов, качает пакет и сверяет SHA-256; ставит снова `pkg`.
//!    Серверы — те же, что для обновлений (`update.cfg`).
//!
//! Сеть последней: установленный пакет и носитель в руках человека не требуют
//! ничего, а сеть требует карты, аренды DHCP и ответа сервера.
//!
//! # Наблюдатель (03.12)
//!
//! Служба `init` — один проход: строка `init: 'drvd' finished` — то, чего ждёт
//! стенд в сотне сценариев и что значит «загрузка кончилась». Поэтому всё, что
//! длится, делает вторая программа, `drvd watch`, запущенная проходом на
//! выходе. Что делал проход, он передаёт ей файлом состояния (номера задач
//! запущенных драйверов в том числе). Наблюдатель:
//!
//! * **горячее подключение** — ждёт изменения переписи ядра
//!   (`SYS_DEVICES`, поколение; его двигает ядро, когда драйвер берёт или
//!   отдаёт устройство, и драйвер USB на подключении) не дольше секунды, а
//!   шину обходит заново на каждом изменении и раз в пять секунд: горячее
//!   подключение PCI ядро само не замечает. Новое устройство без драйвера
//!   обслуживается тем же порядком, что при загрузке.
//! * **перезапуск** — драйвер, кончившийся не нулём (упал, снят), запускается
//!   снова через 1, 2, 4 с; четвёртое падение за пять минут — больше не
//!   запускается до следующей загрузки или просьбы человека. Кончившийся нулём
//!   сделал своё дело — его не трогают.
//! * **просьбы** — файлы в `/var/lib/drvd/ask` (каталог `1777`): их кладут
//!   диспетчер устройств и «Параметры» от имени человека, а `drvd <просьба>` —
//!   из оболочки. Имя файла и есть просьба: `scan`, `find-1234_11e8`,
//!   `update-1234_11e8`, `remove-edu`, `check`; с 13.12 `linux-8086_a370` и
//!   `native-8086_a370` - какой драйвер берёт карту, у которой есть оба
//!   (встроенный и драйвер Linux из пакета): `/etc/drivers.cfg`
//!   (`devnames::choice`), ядро читает его при загрузке.
//! * **каталог** — раз в сутки (и по просьбе), если в машине есть устройство,
//!   которому пакет вообще мог бы пригодиться, и есть сеть: `sysupdate drivers`
//!   кладёт проверенный каталог в `/var/cache/drivers/catalogue`, а служба
//!   считает по нему предложения: «есть драйвер» для устройства без драйвера и
//!   «есть новее» для поставленного пакета. Их показывают «Параметры →
//!   Обновление → Необязательные обновления драйверов» и диспетчер устройств.
//!
//! # Память отказов
//!
//! Ответ «в репозитории такого нет» запоминается на сутки
//! (`/var/lib/drvd/negative`, `vvvv:dddd время`): раньше устройство без
//! драйвера спрашивалось на каждой загрузке. Просьба человека («Найти
//! драйвер») идёт мимо памяти. Удалённый человеком пакет-драйвер записывается в
//! `/var/lib/drvd/declined`: такому устройству служба ничего не ищет сама —
//! иначе удаление сломанного драйвера отменяла бы следующая загрузка.
//!
//! # Файл состояния
//!
//! `/var/lib/drvd/status`, `0644`, переписывается целиком (через `.new` и
//! переименование), строки через табуляцию:
//!
//! ```text
//!   device  <место> <vvvv:dddd> <состояние> <задача> <пакет> <версия> <программа> <пояснение>
//!   offer   <vvvv:dddd> <пакет> <версия> install|update
//!   answer  <vvvv:dddd> <время работы, мс>      ответ на «Найти драйвер» (23.12)
//!   catalogue <время проверки, Unix> <записей для этой архитектуры>
//! ```
//!
//! # Прошивка для встроенного драйвера (03.12)
//!
//! Некоторые драйверы встроены в ядро, но без прошивки производителя карта
//! молчит (Intel Wi-Fi). Ядро тогда пишет в переписи состояние `firmware`, и
//! служба ищет пакет тем же порядком, что драйвер-программу. Пакет прошивки
//! вместо `driver=` несёт `firmware=`: программы нет, файлы ложатся в
//! `/opt/<пакет>/firmware/`, а ядро находит их само (состояние `firmware`).
//!
//! Состояния: `running`, `restarting`, `ended`, `failed`, `missing` (нет нигде),
//! `not-asked` (память отказов), `no-network`, `refused` (`pkg` отказал),
//! `unreachable` (загрузка не удалась), `declined`, `searching`, `firmware`
//! (поставлен пакет прошивки для встроенного драйвера), `licence` (23.12: карту
//! ведёт только несвободный драйвер - нужно согласие человека).
//!
//! # Обновление вместе с системой (23.12)
//!
//! `sysupdate install` скачивает драйверы новой версии заранее
//! (`/var/cache/drivers/next`); первая загрузка новой системы перекладывает
//! их в `/media` ([`take_next`]) и ставит вместо стоящих до того, как запустит
//! ([`Book::upgrade`]) - сеть для этого не нужна. Просьба `medium` (её
//! оставляет `sysupdate refresh`) делает то же на ходу.
//!
//! # Свежая установка без сети (21.12)
//!
//! Ноутбук друга (Sony VAIO, Broadcom BCM43142, Wi-Fi - единственная сеть):
//! после установки диспетчер устройств долго писал <служба ещё не смотрела>.
//! Проход при загрузке писал файл состояния один раз, в конце, а шёл долго:
//! `pkg install` пакета с прошивками с `/media` и минута ожидания адреса на
//! каждое устройство без драйвера (петля `lo` машины без карты - тоже
//! <карта>). Теперь файл пишется до первого устройства (`queued`) и после
//! каждого, сеть ждётся один раз за проход и только если есть настоящая
//! карта (`waiting-network`), а каталог служба спрашивает, когда сеть придёт
//! (`no-network`, `retry_offline`). Запись `drives` с подсистемой
//! (`vvvv:dddd/ssss:ssss`, `fpk::Drive`) берёт только такую карту; запись без
//! подсистемы не берёт карту, которой открытый драйвер не нужен вовсе
//! (`devnames::support::closed_only`, BCM43142).

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use fpk::{Drive, Header, Kind, Manifest, parse_drive};
use osupdate::drivers::Catalogue;
use user_abi::ERR_AGAIN;
use user_progs::{
    Args, Dirent, NetInfo, chmod, close, create, devices, devices_changed, exit, kill, mkdir, netinfo, open,
    println, read, readdir, remove, rename, sleep_ms, spawn, time_now, uid, uptime_ms, wait, wait_now,
    write,
};

const REGISTRY: &str = "/var/lib/pkg";

/// Куда `sysupdate driver` кладёт скачанный пакет.
const DOWNLOADED: &str = "/var/cache/drivers/driver.fpk";
/// Куда `sysupdate drivers` кладёт проверенный каталог.
const CATALOGUE: &str = "/var/cache/drivers/catalogue";

const STATE_DIR: &str = "/var/lib/drvd";
const ASK_DIR: &str = "/var/lib/drvd/ask";
const STATUS: &str = "/var/lib/drvd/status";
const NEGATIVE: &str = "/var/lib/drvd/negative";
const DECLINED: &str = "/var/lib/drvd/declined";
/// Cards whose lack of a driver the person has been told about (23.12).
const TOLD: &str = "/var/lib/drvd/told";
/// Drivers `sysupdate install` fetched for the next version of the system.
const NEXT: &str = "/var/cache/drivers/next";

/// Сколько ждать адреса от DHCP при загрузке, прежде чем сказать «сети нет».
///
/// Минута: на отладочном ядре под эмуляцией аренда приходит за десятки
/// секунд после старта служб. Наблюдатель ждёт меньше — он однопоточный, и
/// минута ожидания задержала бы перезапуск упавшего драйвера.
const NETWORK_WAIT_MS: u64 = 60_000;
const NETWORK_WAIT_LATER_MS: u64 = 5_000;

/// Сколько помнить «в репозитории нет».
const NEGATIVE_TTL_S: u64 = 24 * 3600;
/// Как часто освежать каталог драйверов.
const CATALOGUE_TTL_S: u64 = 24 * 3600;
/// Не чаще, чем раз в столько, если сеть не ответила.
const CATALOGUE_RETRY_MS: u64 = 10 * 60_000;

/// Шаг наблюдателя: столько ждёт изменения переписи.
const TICK_MS: u32 = 1_000;
/// Обход шины — каждые столько шагов (горячее подключение PCI).
const SCAN_TICKS: u32 = 5;
/// Сколько шагов после изменения переписи смотреть, не пришёл ли носитель с
/// пакетами (тома флешки монтируются вслед за её событием).
const MEDIUM_TICKS: u32 = 15;
/// Каталог — не чаще раза в столько шагов.
const CATALOGUE_TICKS: u32 = 10;

/// Перезапусков упавшего драйвера за окно — дальше служба сдаётся.
const RESTART_LIMIT: usize = 3;
const RESTART_WINDOW_MS: u64 = 5 * 60_000;

const CENSUS_LIMIT: usize = 16 * 1024;

/// Буфер манифеста — статик, а не куча: манифест бывает до двух мегабайт, а
/// куча программы меньше (первый прогон 03.12 падал на этом выделении).
/// Программа однопоточна, буфер занят только на время разбора.
static mut MANIFEST: [u8; fpk::MAX_MANIFEST] = [0; fpk::MAX_MANIFEST];

#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x86_64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "aarch64";

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: (argc, argv) приходят от ядра как есть.
    let args = unsafe { Args::new(argc, argv) };
    let code = match args.get(1) {
        None => service(),
        Some("watch") => watch(),
        Some("status") => status(),
        Some("scan") => ask("scan", None),
        Some("check") => ask("check", None),
        Some("medium") => ask("medium", None),
        Some(verb @ ("find" | "install" | "update")) => match args.get(2).filter(|id| parse_drive(id).is_some()) {
            Some(id) => ask(if verb == "install" { "find" } else { verb }, Some(id)),
            None => usage(),
        },
        Some(verb @ ("linux" | "native")) => match args.get(2).filter(|id| parse_drive(id).is_some()) {
            Some(id) => ask(verb, Some(id)),
            None => usage(),
        },
        Some("which") => match args.get(2) {
            Some(id) => which(id),
            None => usage(),
        },
        Some("remove") => match args.get(2).filter(|name| fpk::is_safe_component(name)) {
            Some(name) => ask("remove", Some(name)),
            None => usage(),
        },
        Some(_) => usage(),
    };
    exit(code)
}

fn usage() -> i64 {
    println("usage: drvd [watch | status | scan | check | medium | find vvvv:dddd | update vvvv:dddd | which vvvv:dddd[/ssss:ssss] | remove <package> | linux vvvv:dddd | native vvvv:dddd]");
    println("  without arguments: the boot pass of the service (run by init)");
    2
}

// ---------------------------------------------------------------------------
// Проход при загрузке
// ---------------------------------------------------------------------------

fn service() -> i64 {
    if uid() != 0 {
        println("drvd: the service runs as root; for a person there are 'drvd find', 'drvd scan', 'drvd status'");
        return 1;
    }
    prepare_dirs();
    // Состояние прошлой загрузки не годится: номера задач и места на шине —
    // этой. Память отказов и «удалённые человеком» живут в своих файлах.
    let mut book = Book::default();
    // What the medium holds before the pass: a stick mounted while the pass
    // runs (the Live system) is new to the watcher, and it looks again.
    take_next();
    book.upgrade();
    book.medium = user_progs::medium::signature();
    let wanted: Vec<OnBus> = census().into_iter().filter(OnBus::wants_package).collect();
    // 21.12 (a Sony VAIO: <drvd has not looked at this device yet> long
    // after the first sign-in): the status file before the first device and
    // after each one - the pass waits for `pkg` and for the network, and the
    // device manager had nothing to read until the pass ended.
    for found in &wanted {
        let at = book.entry(&found.place, found.vendor, found.device, found.subsystem);
        book.set(at, State::Queued, "");
    }
    book.save();
    if !wanted.is_empty() {
        println(&format!("drvd: the boot pass looks at {} device(s) without a driver ({STATUS})", wanted.len()));
    }
    for found in &wanted {
        book.serve(&found.place, found.vendor, found.device, found.subsystem, Why::Boot);
        book.save();
    }
    if wanted.is_empty() {
        println("drvd: every device on the bus has a driver");
    }
    book.save();
    let task = spawn("/bin/drvd watch");
    if task < 0 {
        println(&format!("drvd: cannot start the watcher ({task}); new devices wait for the next boot"));
    } else {
        println(&format!("drvd: watching for new devices and for drivers that stop (#{task})"));
    }
    0
}

/// Каталоги службы. Каталог просьб открыт всем на запись (`1777`): просьбу
/// оставляет человек, а исполняет её служба от root.
fn prepare_dirs() {
    let _ = mkdir(STATE_DIR, 0o755);
    let _ = mkdir(ASK_DIR, 0o1777);
    let _ = chmod(ASK_DIR, 0o1777);
    let _ = mkdir("/var/cache", 0o755);
    let _ = mkdir("/var/cache/drivers", 0o755);
    // 21.12: `ddk run` leaves its developer package here (pkg checks the
    // signature of the developer key, the mode must be on).
    let _ = mkdir("/var/spool", 0o755);
    let _ = mkdir(DEV_SPOOL, 0o1777);
    let _ = chmod(DEV_SPOOL, 0o1777);
}

/// Where `ddk run` puts its package (21.12).
const DEV_SPOOL: &str = "/var/spool/ddk";

/// The driver developer mode of the DDK (21.12): `/etc/ddk.cfg`, written by
/// the kernel after the person confirmed `ddk devmode on` on the screen.
fn devmode_on() -> bool {
    read_text("/etc/ddk.cfg", 1024).is_some_and(|text| text.lines().any(|line| line.trim() == "devmode=1"))
}

// ---------------------------------------------------------------------------
// Наблюдатель
// ---------------------------------------------------------------------------

fn watch() -> i64 {
    if uid() != 0 {
        println("drvd: only root watches the devices");
        return 1;
    }
    prepare_dirs();
    let mut book = Book::load();
    book.rescan();
    // A boot pass that stopped half-way (21.12) left devices queued or
    // waiting: the watcher looks at them itself.
    for at in 0..book.entries.len() {
        if matches!(book.entries[at].state, State::Queued | State::WaitingNetwork | State::Searching) {
            let entry = &book.entries[at];
            let (place, vendor, device, subsystem) = (entry.place.clone(), entry.vendor, entry.device, entry.subsystem);
            book.serve(&place, vendor, device, subsystem, Why::Scan);
        }
    }
    if book.dirty {
        book.save();
    }
    let mut generation = 1u32;
    let mut tick = 0u32;
    // Шагов, в которые ещё смотреть носители после изменения переписи.
    let mut medium_ticks = 0u32;
    loop {
        let next = devices_changed(generation, TICK_MS);
        let changed = next != generation;
        generation = next;
        tick = tick.wrapping_add(1);
        if changed {
            medium_ticks = MEDIUM_TICKS;
        }

        book.requests();
        book.reap();
        book.restart_due();
        book.catalogue_done();
        if changed || tick % SCAN_TICKS == 0 {
            book.rescan();
            book.retry_offline();
        }
        // Носители - только после изменения переписи (22.12): флешку, карту
        // и их тома ядро объявляет событием USB (`usb::events`, оно двигает
        // перепись), а ISO внутри флешки (Ventoy) монтируется следом - потому
        // ещё [`MEDIUM_TICKS`] шагов после события. Прежде обход раз в 5 с
        // искал `/usb*/FREEOS/PKG` всегда - чтение каталога смонтированной
        // флешки или карты раз в 5 с в простое.
        if medium_ticks > 0 {
            medium_ticks -= 1;
            if changed || medium_ticks % SCAN_TICKS == 0 {
                book.medium_changed();
            }
        }
        if tick % CATALOGUE_TICKS == 3 {
            book.refresh_catalogue(false);
        }
        if book.dirty {
            book.save();
        }
        // After the state file: the card of a notification opens the device
        // manager, which reads it.
        if changed || tick % SCAN_TICKS == 1 {
            book.tell();
        }
    }
}

/// Почему служба ищет драйвер — от этого зависит, верить ли памяти отказов.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    /// Проход при загрузке.
    Boot,
    /// Устройство появилось после загрузки.
    Plugged,
    /// Просьба обойти шину заново.
    Scan,
    /// Человек попросил найти драйвер именно этому устройству.
    Asked,
    /// Человек попросил версию из каталога вместо установленной.
    Update,
}

impl Why {
    /// Сама ли служба решила искать (тогда — с памятью отказов).
    const fn on_its_own(self) -> bool {
        matches!(self, Self::Boot | Self::Plugged | Self::Scan)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    Restarting,
    Ended,
    Failed,
    Missing,
    NotAsked,
    NoNetwork,
    Refused,
    Unreachable,
    Declined,
    Searching,
    /// Firmware package installed for a built-in driver.
    Firmware,
    /// Only a non-free driver runs the card (23.12, Broadcom wl): the person
    /// agrees to its licence in the device manager first.
    Licence,
    /// The boot pass knows the device and has not looked at it yet (21.12).
    Queued,
    /// Nothing installed or on the medium; the pass waits for the address of
    /// the network card to ask the catalogue (21.12).
    WaitingNetwork,
}

impl State {
    const ALL: [Self; 15] = [
        Self::Licence,
        Self::Running,
        Self::Restarting,
        Self::Ended,
        Self::Failed,
        Self::Missing,
        Self::NotAsked,
        Self::NoNetwork,
        Self::Refused,
        Self::Unreachable,
        Self::Declined,
        Self::Searching,
        Self::Firmware,
        Self::Queued,
        Self::WaitingNetwork,
    ];

    const fn tag(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Restarting => "restarting",
            Self::Ended => "ended",
            Self::Failed => "failed",
            Self::Missing => "missing",
            Self::NotAsked => "not-asked",
            Self::NoNetwork => "no-network",
            Self::Refused => "refused",
            Self::Unreachable => "unreachable",
            Self::Declined => "declined",
            Self::Searching => "searching",
            Self::Firmware => "firmware",
            Self::Licence => "licence",
            Self::Queued => "queued",
            Self::WaitingNetwork => "waiting-network",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.tag() == text)
    }
}

/// Устройство без встроенного драйвера, которое служба взяла на себя.
struct Entry {
    place: String,
    vendor: u16,
    device: u16,
    state: State,
    /// Задача драйвера, пока `Running`.
    task: i64,
    package: String,
    version: String,
    driver: String,
    note: String,
    /// Когда драйвер падал (время работы системы, мс) — для предела.
    stops: Vec<u64>,
    /// Когда запускать снова (`Restarting`).
    retry_at: u64,
    seen: bool,
    /// The subsystem of the card (census, 21.12): `drives` entries with one.
    subsystem: Option<(u16, u16)>,
    /// The class of the card in words (census), for [`Book::tell`].
    what: String,
}

impl Entry {
    fn id(&self) -> String {
        hex_id(self.vendor, self.device)
    }

    fn program(&self) -> String {
        format!("/opt/{}/{}", self.package, self.driver)
    }
}

/// Предложение каталога для устройства этой машины.
struct Offer {
    vendor: u16,
    device: u16,
    package: String,
    version: String,
    /// `install` — драйвера нет, `update` — в каталоге новее поставленного.
    kind: &'static str,
}

#[derive(Default)]
struct Book {
    entries: Vec<Entry>,
    offers: Vec<Offer>,
    catalogue_time: u64,
    catalogue_count: usize,
    /// Когда наблюдатель последний раз ходил за каталогом (время работы).
    catalogue_tried_ms: u64,
    /// `sysupdate drivers`, который ещё идёт (ноль — не идёт).
    catalogue_task: i64,
    /// Что лежало на носителе, когда служба смотрела туда последний раз
    /// (`user_progs::medium::signature`, 13.12).
    medium: String,
    dirty: bool,
    /// The boot pass has waited for the network once (21.12): the next
    /// devices do not wait again.
    boot_waited: bool,
    /// Searches the person asked for: the device and when it was answered.
    answers: Vec<(String, u64)>,
}

impl Book {
    /// Прочитать файл состояния, оставленный проходом при загрузке (или
    /// прошлым наблюдателем этой же загрузки).
    fn load() -> Self {
        let mut book = Self::default();
        let Some(text) = read_text(STATUS, 64 * 1024) else {
            return book;
        };
        for line in text.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields.first().copied() {
                Some("device") if fields.len() >= 9 => {
                    let (Some((vendor, device)), Some(state)) = (parse_drive(fields[2]), State::parse(fields[3])) else {
                        continue;
                    };
                    book.entries.push(Entry {
                        place: fields[1].to_string(),
                        vendor,
                        device,
                        state,
                        task: fields[4].parse().unwrap_or(0),
                        package: fields[5].to_string(),
                        version: fields[6].to_string(),
                        driver: fields[7].to_string(),
                        note: fields[8].to_string(),
                        stops: Vec::new(),
                        retry_at: 0,
                        seen: true,
                        subsystem: fields.get(9).and_then(|text| parse_drive(text)),
                        what: String::new(),
                    });
                }
                Some("catalogue") if fields.len() >= 3 => {
                    book.catalogue_time = fields[1].parse().unwrap_or(0);
                    book.catalogue_count = fields[2].parse().unwrap_or(0);
                }
                Some("medium") if fields.len() >= 2 => book.medium = fields[1].to_string(),
                _ => {}
            }
        }
        // Предложения — заново по каталогу на диске: установленное могло
        // измениться с тех пор, как их считали.
        book.compute_offers(false);
        book
    }

    fn save(&mut self) {
        let mut text = String::from(
            "# drvd status: devices without a driver in the kernel, as the service sees them (see /bin/drvd)\n",
        );
        for entry in &self.entries {
            text.push_str(&format!(
                "device\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                entry.place,
                entry.id(),
                entry.state.tag(),
                if entry.state == State::Running { entry.task } else { 0 },
                entry.package,
                entry.version,
                entry.driver,
                entry.note.replace(['\t', '\n'], " "),
                // 21.12: the tenth field, read by `load` (the device manager
                // takes the first nine).
                entry.subsystem.map_or(String::from("-"), |(vendor, device)| hex_id(vendor, device))
            ));
        }
        for offer in &self.offers {
            text.push_str(&format!(
                "offer\t{}\t{}\t{}\t{}\n",
                hex_id(offer.vendor, offer.device),
                offer.package,
                offer.version,
                offer.kind
            ));
        }
        for (id, when) in &self.answers {
            text.push_str(&format!("answer\t{id}\t{when}\n"));
        }
        text.push_str(&format!("catalogue\t{}\t{}\n", self.catalogue_time, self.catalogue_count));
        text.push_str(&format!("medium\t{}\n", self.medium.replace(['\t', '\n'], " ")));
        if !write_text(STATUS, &text) {
            println("drvd: cannot write /var/lib/drvd/status");
        }
        self.dirty = false;
    }

    fn find(&self, place: &str, vendor: u16, device: u16) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| entry.place == place && entry.vendor == vendor && entry.device == device)
    }

    fn entry(&mut self, place: &str, vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> usize {
        if let Some(at) = self.find(place, vendor, device) {
            return at;
        }
        self.entries.push(Entry {
            place: place.to_string(),
            vendor,
            device,
            state: State::Missing,
            task: 0,
            package: String::new(),
            version: String::new(),
            driver: String::new(),
            note: String::new(),
            stops: Vec::new(),
            retry_at: 0,
            seen: true,
            subsystem,
            what: String::new(),
        });
        self.entries.len() - 1
    }

    fn set(&mut self, at: usize, state: State, note: &str) {
        let entry = &mut self.entries[at];
        entry.state = state;
        entry.note = note.to_string();
        if state != State::Running {
            entry.task = 0;
        }
        self.dirty = true;
    }

    /// Найти драйвер устройству и запустить его.
    fn serve(&mut self, place: &str, vendor: u16, device: u16, subsystem: Option<(u16, u16)>, why: Why) {
        let id = hex_id(vendor, device);
        let at = self.entry(place, vendor, device, subsystem);
        if why != Why::Asked && devnames::support::closed_only(vendor, device, subsystem) {
            println(&format!("drvd: {id}: no open driver runs this card (only the closed Broadcom wl)"));
        }
        if why.on_its_own() && listed(DECLINED, &id).is_some() {
            println(&format!(
                "drvd: {id}: the person removed its driver; not looking for another (Device Manager can)"
            ));
            self.set(at, State::Declined, "the person removed its driver");
            return;
        }
        if why != Why::Update {
            if let Some(found) = installed(vendor, device, subsystem) {
                if closed_part_missing(&found.package) {
                    self.entries[at].package = found.package;
                    self.entries[at].version = found.version;
                    println(&format!("drvd: {id}: the closed part of its driver is not here yet; the person installs it from the device manager"));
                    self.set(at, State::Licence, "the closed part is not here yet");
                    return;
                }
                self.start(at, found);
                return;
            }
            // 23.12: no free driver exists at all - neither the medium nor the
            // catalogue has anything to look for.
            if devnames::support::closed_only(vendor, device, subsystem) {
                self.offer_licence(at);
                return;
            }
            if let Some(found) = firmware_package(vendor, device, subsystem) {
                self.firmware_ready(at, found);
                return;
            }
            if let Some(file) = on_media(vendor, device, subsystem) {
                println(&format!("drvd: {id} is driven by {file}; installing it"));
                // 21.12: `pkg` with the firmware a package requires takes a
                // while on a slow disk; the device manager says what goes on.
                self.set(at, State::Searching, &format!("installing {file}"));
                self.save();
                let code = wait(spawn(&format!("/bin/pkg install {file}")));
                if code != 0 {
                    println(&format!("drvd: pkg refused the package ({code})"));
                    self.set(at, State::Refused, &format!("pkg refused {file} ({code})"));
                    return;
                }
                match (installed(vendor, device, subsystem), firmware_package(vendor, device, subsystem)) {
                    (Some(found), _) => self.start(at, found),
                    (None, Some(found)) => self.firmware_ready(at, found),
                    (None, None) => {
                        println("drvd: the package installed, but does not name a driver program");
                        self.set(at, State::Refused, "the package names no driver program");
                    }
                }
                return;
            }
        }
        self.from_repository(at, why);
    }

    /// Only Broadcom's closed `wl` runs the card: it is offered, never
    /// installed by the service itself (23.12).
    fn offer_licence(&mut self, at: usize) {
        println(&format!("drvd: {}: only the non-free driver broadcom-wl runs this card; it is offered in the device manager", self.entries[at].id()));
        self.set(at, State::Licence, "the non-free driver needs the person's consent");
    }

    /// Newer versions of the installed driver packages from the medium
    /// (23.12): `/media` after a system update, a stick. A running driver is
    /// stopped for it and started again.
    fn upgrade(&mut self) {
        let have: Vec<(String, String, [u8; 32])> = registry_files()
            .into_iter()
            .filter(|file| !file.starts_with("ddk-"))
            .filter_map(|file| {
                let name = file.strip_suffix(".pkg")?.to_string();
                with_registry(&file, |manifest| {
                    if manifest.field("drives").is_none() && !name.ends_with("-firmware") {
                        return None;
                    }
                    Some((name.clone(), manifest.version().unwrap_or("0").to_string(), user_progs::medium::manifest_hash(manifest.text().as_bytes())))
                })
            })
            .collect();
        if have.is_empty() {
            return;
        }
        // SAFETY: см. `MANIFEST`.
        let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
        let found = user_progs::medium::packages(buffer, |_, manifest| manifest.name().is_ok_and(|name| have.iter().any(|(have, ..)| have == name)));
        // Firmware first: the new driver may ask for the new file.
        let (firmware, drivers): (Vec<_>, Vec<_>) = found.into_iter().partition(|package| package.name.ends_with("-firmware"));
        for package in firmware.into_iter().chain(drivers) {
            let Some((_, version, manifest)) = have.iter().find(|(name, ..)| *name == package.name) else { continue };
            if !osupdate::replaces(&package.version, Some(&package.manifest), version, Some(manifest)) {
                continue;
            }
            // 23.12: a network, Wi-Fi or card reader driver at work is not
            // stopped under the person (a download, an open file on the
            // card): the next boot updates it before it starts.
            let running = self.entries.iter().any(|entry| entry.package == package.name && entry.state == State::Running);
            if running && (package.name.starts_with("ldhost") || package.name == "broadcom-wl") {
                println(&format!("drvd: {}: {version} is at work, {} is {}; it will be updated at the next boot", package.name, package.path, package.version));
                continue;
            }
            println(&format!("drvd: {}: {version} is installed, {} is {}; updating it", package.name, package.path, package.version));
            let mut stopped = Vec::new();
            for at in 0..self.entries.len() {
                if self.entries[at].package == package.name && self.entries[at].state == State::Running {
                    self.stop_driver(at);
                    stopped.push(at);
                }
            }
            if !stopped.is_empty() {
                // The kernel lets the card go when the program is gone.
                sleep_ms(500);
            }
            let code = wait(spawn(&format!("/bin/pkg install {}", package.path)));
            println(&if code == 0 {
                format!("drvd: {} updated to {}", package.name, package.version)
            } else {
                format!("drvd: {} was not updated: pkg refused ({code})", package.name)
            });
            for at in stopped {
                let (vendor, device, subsystem) = (self.entries[at].vendor, self.entries[at].device, self.entries[at].subsystem);
                if let Some(found) = installed(vendor, device, subsystem) {
                    self.start(at, found);
                }
            }
        }
    }

    /// Say it on the desktop, once per card (23.12): a network card without a
    /// driver is the one thing a person cannot look up on the network.
    fn tell(&mut self) {
        for entry in &self.entries {
            let id = entry.id();
            let network = entry.what.contains("network") || entry.what.contains("ethernet");
            let (title, body) = match entry.state {
                State::Licence => (
                    "Wi-Fi-карте нужен драйвер Broadcom",
                    "Он несвободный, поэтому без вас не ставится. Откройте «Диспетчер устройств», выберите карту, вкладка «Драйвер» › «Установить драйвер Broadcom».",
                ),
                State::Missing | State::NoNetwork | State::NotAsked | State::Unreachable if network => (
                    "Нет драйвера для сетевой карты",
                    "Подключите телефон по USB (режим модема) или кабель - драйвер найдётся сам. Подробно: «Диспетчер устройств» › карта › «Драйвер».",
                ),
                _ => continue,
            };
            if listed(TOLD, &id).is_some() {
                continue;
            }
            if user_progs::notify_post_as("Диспетчер устройств", title, body).is_some() {
                println(&format!("drvd: {id}: told the person: {title}"));
                remember(TOLD, &id);
            }
        }
    }

    /// Спросить репозиторий (Д4): скачать, поставить, запустить.
    fn from_repository(&mut self, at: usize, why: Why) {
        let (vendor, device, subsystem) = (self.entries[at].vendor, self.entries[at].device, self.entries[at].subsystem);
        let id = hex_id(vendor, device);
        if why.on_its_own() {
            if let Some(when) = listed(NEGATIVE, &id) {
                let now = time_now();
                if when != 0 && now >= when && now - when < NEGATIVE_TTL_S {
                    println(&format!(
                        "drvd: {id} was not in the repository {} ago; not asking again for {} (Device Manager asks at once)",
                        span(now - when),
                        span(NEGATIVE_TTL_S - (now - when))
                    ));
                    self.set(at, State::NotAsked, "not in the repository a short while ago");
                    return;
                }
            }
        }
        if why == Why::Update {
            // Новее ли то, что в каталоге, — по каталогу на диске; не знаем —
            // спросим сеть, и `pkg` не даст поставить то же самое второй раз.
            if let (Some(have), Some(offer)) = (installed(vendor, device, subsystem), catalogue_entry(vendor, device, subsystem)) {
                if !osupdate::newer(&offer.1, &have.version) {
                    println(&format!(
                        "drvd: {id}: {} {} is already the newest the catalogue knows",
                        have.package, have.version
                    ));
                    return;
                }
            }
        }
        // 21.12: the boot pass waits for the address once, not a minute for
        // every device without a driver; the watcher asks the catalogue for
        // the rest when the network comes (`retry_offline`).
        let wait_ms = match why {
            Why::Boot if self.boot_waited => 0,
            Why::Boot => NETWORK_WAIT_MS,
            _ => NETWORK_WAIT_LATER_MS,
        };
        if why == Why::Boot {
            self.boot_waited = true;
        }
        let ready = network_ready(wait_ms, || {
            self.set(at, State::WaitingNetwork, "");
            self.save();
        });
        if !ready {
            println(&format!(
                "drvd: no driver for {id}, neither installed nor on the medium, and there is no network to ask"
            ));
            self.set(at, State::NoNetwork, "");
            return;
        }
        if why == Why::Update {
            println(&format!("drvd: asking the repository for a newer driver for {id}"));
        } else {
            println(&format!("drvd: {id} is neither installed nor on the medium; asking the repository"));
        }
        self.set(at, State::Searching, "");
        self.save();

        match wait(spawn(&format!("/bin/sysupdate driver {id}"))) {
            0 => {}
            3 => {
                println(&format!(
                    "drvd: no driver for {id} anywhere: not installed, not on the medium, not in the repository"
                ));
                remember(NEGATIVE, &id);
                if devnames::support::wl_runs(vendor, device, subsystem) {
                    self.offer_licence(at);
                } else {
                    self.set(at, State::Missing, "not in the repository");
                }
                return;
            }
            code => {
                println(&format!("drvd: the download failed ({code})"));
                self.set(at, State::Unreachable, &format!("the download failed ({code})"));
                return;
            }
        }
        forget(NEGATIVE, &id);

        if why == Why::Update {
            // `pkg` не ставит пакет поверх поставленного: старый драйвер
            // останавливается и снимается, потом ставится новый.
            if let Some(old) = installed(vendor, device, subsystem) {
                self.stop_driver(at);
                let code = wait(spawn(&format!("/bin/pkg remove {}", old.package)));
                if code != 0 {
                    println(&format!("drvd: pkg could not remove {} {} ({code})", old.package, old.version));
                }
            }
        }
        // Ставит `pkg`, как с носителя: подпись пакета и право `devices` —
        // его дело (Д2), а не этой службы и не качавшей программы.
        let code = wait(spawn(&format!("/bin/pkg install {DOWNLOADED}")));
        // Скачанный файл больше не нужен: установленное лежит в `/opt`.
        let _ = remove(DOWNLOADED);
        if code != 0 {
            println(&format!("drvd: pkg refused the downloaded package ({code})"));
            self.set(at, State::Refused, &format!("pkg refused the downloaded package ({code})"));
            return;
        }
        match (installed(vendor, device, subsystem), firmware_package(vendor, device, subsystem)) {
            (Some(found), _) => self.start(at, found),
            (None, Some(found)) => self.firmware_ready(at, found),
            (None, None) => {
                println("drvd: the package installed, but does not name a driver program");
                self.set(at, State::Refused, "the package names no driver program");
            }
        }
        self.compute_offers(true);
    }

    /// Запустить драйвер. Не ждём: драйвер живёт столько, сколько устройство.
    fn start(&mut self, at: usize, found: Found) {
        let entry = &mut self.entries[at];
        entry.package = found.package;
        entry.version = found.version;
        entry.driver = found.driver;
        let program = entry.program();
        let id = entry.id();
        let task = spawn(&format!("{program} {id} {}", entry.place));
        println(&format!("drvd: started {program} for {id} as #{task}"));
        if task < 0 {
            self.set(at, State::Failed, &format!("cannot start {program} ({task})"));
            return;
        }
        self.set(at, State::Running, "");
        self.entries[at].task = task;
    }

    /// A firmware package for a built-in driver is in place: nothing to run,
    /// the kernel takes the files from `/opt/<package>/firmware`.
    fn firmware_ready(&mut self, at: usize, found: Found) {
        let entry = &mut self.entries[at];
        entry.package = found.package;
        entry.version = found.version;
        entry.driver.clear();
        println(&format!(
            "drvd: {}: firmware package {} {} is installed; the kernel driver loads it from /opt/{}/firmware",
            entry.id(),
            entry.package,
            entry.version,
            entry.package
        ));
        self.set(at, State::Firmware, "firmware for the kernel driver");
    }

    /// Остановить свой драйвер устройства и дождаться его конца.
    fn stop_driver(&mut self, at: usize) {
        let task = self.entries[at].task;
        if self.entries[at].state == State::Running && task > 0 {
            let _ = kill(task as u32);
            let _ = wait(task);
        }
        // Не «упал»: остановили мы.
        self.set(at, State::Ended, "stopped by the service");
    }

    /// Кто из драйверов кончился.
    fn reap(&mut self) {
        let now = uptime_ms();
        for at in 0..self.entries.len() {
            if self.entries[at].state != State::Running || self.entries[at].task <= 0 {
                continue;
            }
            let code = wait_now(self.entries[at].task);
            if code == ERR_AGAIN {
                continue;
            }
            let (program, id) = (self.entries[at].program(), self.entries[at].id());
            if code == 0 {
                println(&format!("drvd: {program} for {id} finished (code 0)"));
                self.set(at, State::Ended, "the driver finished");
                continue;
            }
            let entry = &mut self.entries[at];
            entry.stops.retain(|when| now.saturating_sub(*when) < RESTART_WINDOW_MS);
            entry.stops.push(now);
            let stops = entry.stops.len();
            if stops > RESTART_LIMIT {
                println(&format!(
                    "drvd: {program} for {id} stopped {stops} times in 5 min (code {code}); not starting it again until the next boot (Device Manager can)"
                ));
                self.set(at, State::Failed, &format!("stopped {stops} times in 5 min, last code {code}"));
            } else {
                let delay = 1_000u64 << (stops - 1);
                println(&format!(
                    "drvd: {program} for {id} stopped (code {code}); starting it again in {} s ({stops} of {RESTART_LIMIT})",
                    delay / 1_000
                ));
                self.set(at, State::Restarting, &format!("stopped with code {code}"));
                self.entries[at].retry_at = now + delay;
            }
        }
    }

    /// Перезапустить тех, чей срок подошёл.
    fn restart_due(&mut self) {
        let now = uptime_ms();
        for at in 0..self.entries.len() {
            if self.entries[at].state != State::Restarting || self.entries[at].retry_at > now {
                continue;
            }
            let (vendor, device, subsystem) = (self.entries[at].vendor, self.entries[at].device, self.entries[at].subsystem);
            match installed(vendor, device, subsystem) {
                Some(found) => self.start(at, found),
                None => self.set(at, State::Missing, "the package is gone"),
            }
        }
    }

    /// Сверить книгу с шиной: новые устройства без драйвера — обслужить,
    /// ушедшие — забыть.
    fn rescan(&mut self) {
        for entry in &mut self.entries {
            entry.seen = false;
        }
        let bus = census();
        for found in &bus {
            if let Some(at) = self.find(&found.place, found.vendor, found.device) {
                self.entries[at].seen = true;
                self.entries[at].what.clone_from(&found.what);
                continue;
            }
            if !found.wants_package() {
                // Встроенный драйвер, мост — или драйвер-программа, которую
                // запустил человек: это не дело службы.
                continue;
            }
            if found.state == "firmware" {
                println(&format!(
                    "drvd: {} at {}: the kernel driver {} has no firmware; looking for its package",
                    hex_id(found.vendor, found.device),
                    found.place,
                    found.driver
                ));
            } else {
                println(&format!(
                    "drvd: {} appeared at {} after boot; looking for its driver",
                    hex_id(found.vendor, found.device),
                    found.place
                ));
            }
            self.serve(&found.place, found.vendor, found.device, found.subsystem, Why::Plugged);
            if let Some(at) = self.find(&found.place, found.vendor, found.device) {
                self.entries[at].seen = true;
                self.entries[at].what.clone_from(&found.what);
            }
        }
        let before = self.entries.len();
        self.entries.retain(|entry| {
            if !entry.seen {
                println(&format!("drvd: {} at {} is gone", entry.id(), entry.place));
            }
            entry.seen
        });
        if self.entries.len() != before {
            self.dirty = true;
        }
    }

    /// Устройства, которым не нашлось драйвера без сети, — когда сеть пришла.
    fn retry_offline(&mut self) {
        if !self.entries.iter().any(|entry| entry.state == State::NoNetwork) || !network_up() {
            return;
        }
        for at in 0..self.entries.len() {
            if self.entries[at].state == State::NoNetwork {
                let (place, vendor, device, subsystem) =
                    (self.entries[at].place.clone(), self.entries[at].vendor, self.entries[at].device, self.entries[at].subsystem);
                self.serve(&place, vendor, device, subsystem, Why::Scan);
            }
        }
    }

    /// A medium came (13.12: the Live stick or Ventoy mounts after the boot
    /// pass, a stick with packages is plugged in): devices still without a
    /// driver look at it, if it has a package for them.
    fn medium_changed(&mut self) {
        let now = user_progs::medium::signature();
        if now == self.medium {
            return;
        }
        self.medium = now;
        self.dirty = true;
        for at in 0..self.entries.len() {
            if !matches!(
                self.entries[at].state,
                State::Missing | State::NotAsked | State::NoNetwork | State::Unreachable
            ) {
                continue;
            }
            let (place, vendor, device, subsystem) = (self.entries[at].place.clone(), self.entries[at].vendor, self.entries[at].device, self.entries[at].subsystem);
            let Some(file) = on_media(vendor, device, subsystem) else { continue };
            println(&format!("drvd: {}: the medium has changed, {file} drives it", hex_id(vendor, device)));
            self.serve(&place, vendor, device, subsystem, Why::Scan);
        }
    }

    // -- Просьбы ------------------------------------------------------------

    fn requests(&mut self) {
        let dir = open(ASK_DIR);
        if dir < 0 {
            return;
        }
        let mut names = Vec::new();
        let mut entry = Dirent::default();
        while readdir(dir, &mut entry) {
            if let Some(name) = entry.name().filter(|name| !name.starts_with('.')) {
                names.push(name.to_string());
            }
        }
        close(dir);
        for name in names {
            let _ = remove(&format!("{ASK_DIR}/{name}"));
            self.handle(&name);
        }
    }

    /// Answer a request; a search for one device leaves its time in the state
    /// file (`answer`, 23.12): the device manager shows the outcome of the
    /// button, not of the look before it.
    fn handle(&mut self, name: &str) {
        self.answer(name);
        if let Some(("find" | "update", id)) = name.split_once('-') {
            let id = id.replace('_', ":");
            self.answers.retain(|(have, _)| *have != id);
            self.answers.push((id, uptime_ms()));
        }
    }

    fn answer(&mut self, name: &str) {
        let (verb, argument) = name.split_once('-').unwrap_or((name, ""));
        let argument = argument.replace('_', ":");
        match verb {
            "scan" => {
                println("drvd: asked to look at the bus again");
                self.rescan();
                for at in 0..self.entries.len() {
                    if matches!(
                        self.entries[at].state,
                        State::Missing | State::NotAsked | State::NoNetwork | State::Refused | State::Unreachable | State::Licence
                    ) {
                        let (place, vendor, device, subsystem) =
                            (self.entries[at].place.clone(), self.entries[at].vendor, self.entries[at].device, self.entries[at].subsystem);
                        self.serve(&place, vendor, device, subsystem, Why::Scan);
                    }
                }
            }
            "find" | "update" => {
                let Some((vendor, device)) = parse_drive(&argument) else {
                    println(&format!("drvd: '{argument}' is not vendor:device"));
                    return;
                };
                let Some((place, subsystem)) = self.place_of(vendor, device) else {
                    println(&format!("drvd: there is no {argument} on the bus without a driver of the kernel"));
                    return;
                };
                forget(DECLINED, &argument);
                if verb == "find" {
                    println(&format!("drvd: asked to find a driver for {argument}"));
                    // Драйвер уже работает — искать нечего.
                    if let Some(at) = self.find(&place, vendor, device) {
                        if self.entries[at].state == State::Running {
                            println(&format!("drvd: {argument} already has its driver running"));
                            return;
                        }
                        self.entries[at].stops.clear();
                    }
                    self.serve(&place, vendor, device, subsystem, Why::Asked);
                } else {
                    println(&format!("drvd: asked to update the driver of {argument}"));
                    self.serve(&place, vendor, device, subsystem, Why::Update);
                }
            }
            "linux" | "native" => choose_driver(&argument, verb == "linux"),
            // 21.12, the DDK: `ddk run` / `ddk stop` (the package name keeps
            // its dashes: only the first one separates the verb).
            "devrun" => self.dev_run(&name[7..]),
            "devstop" => self.dev_stop(&name[8..]),
            "remove" => self.remove_package(&argument),
            // 23.12: `sysupdate refresh` put newer driver packages into /media.
            "medium" => {
                println("drvd: asked to take newer drivers from the medium");
                self.upgrade();
                self.medium_changed();
            }
            "check" => {
                println("drvd: asked to check the driver catalogue");
                self.refresh_catalogue(true);
            }
            _ => println(&format!("drvd: unknown request '{name}'")),
        }
        self.dirty = true;
    }

    /// Где на шине стоит устройство без встроенного драйвера.
    fn place_of(&self, vendor: u16, device: u16) -> Option<(String, Option<(u16, u16)>)> {
        census()
            .into_iter()
            .find(|found| {
                found.vendor == vendor
                    && found.device == device
                    && (found.driver == "-" || found.driver == "a driver program" || found.state == "firmware")
                    && found.state != "not-needed"
            })
            .map(|found| (found.place, found.subsystem))
    }

    /// `ddk run` (21.12): install the developer package `/var/spool/ddk/<name>.fpk`
    /// (`pkg` checks the developer key) and give it the cards it drives,
    /// stopping whatever drove them.
    fn dev_run(&mut self, name: &str) {
        if !name.starts_with("ddk-") || !fpk::is_safe_component(name) {
            println(&format!("drvd: '{name}' is not a developer package (ddk-*)"));
            return;
        }
        if !devmode_on() {
            println(&format!("drvd: {name}: the driver developer mode is off; not installing it (ddk devmode on)"));
            return;
        }
        let file = format!("{DEV_SPOOL}/{name}.fpk");
        println(&format!("drvd: developer package {file}: installing it (driver developer mode)"));
        // Its previous build may still drive the card; it is stopped below.
        let code = wait(spawn(&format!("/bin/pkg install --force {file}")));
        if code != 0 {
            println(&format!("drvd: pkg refused the developer package {name} ({code})"));
            return;
        }
        let Some(ids) = package_drives(name) else {
            println(&format!("drvd: {name} installed, but names no device"));
            return;
        };
        for id in &ids {
            let Some((vendor, device)) = parse_drive(id) else { continue };
            let mut places: Vec<(String, Option<(u16, u16)>)> = self.entries.iter().filter(|e| e.vendor == vendor && e.device == device).map(|e| (e.place.clone(), e.subsystem)).collect();
            if places.is_empty() {
                places.extend(census().into_iter().filter(|f| f.vendor == vendor && f.device == device).map(|f| (f.place, f.subsystem)));
            }
            if places.is_empty() {
                println(&format!("drvd: {name}: there is no {id} on the bus"));
                continue;
            }
            for (place, subsystem) in places {
                let at = self.entry(&place, vendor, device, subsystem);
                if self.entries[at].state == State::Running {
                    println(&format!("drvd: {id}: stopping {} for the developer package {name}", self.entries[at].program()));
                    self.stop_driver(at);
                    // The kernel lets the card go when the program is gone.
                    sleep_ms(500);
                }
                self.entries[at].stops.clear();
                match installed(vendor, device, subsystem).filter(|found| found.package == name) {
                    Some(found) => self.start(at, found),
                    None => println(&format!("drvd: {name}: installed, but not chosen for {id}")),
                }
            }
        }
    }

    /// `ddk stop` (21.12): remove the developer package; its cards go back to
    /// the driver they would have without it.
    fn dev_stop(&mut self, name: &str) {
        if !name.starts_with("ddk-") || !fpk::is_safe_component(name) {
            return;
        }
        let ids = package_drives(name).unwrap_or_default();
        for at in 0..self.entries.len() {
            if self.entries[at].package == name {
                self.stop_driver(at);
            }
        }
        let code = wait(spawn(&format!("/bin/pkg remove {name}")));
        println(&format!("drvd: developer package {name} removed ({code})"));
        sleep_ms(500);
        for id in &ids {
            let Some((vendor, device)) = parse_drive(id) else { continue };
            let places: Vec<(String, Option<(u16, u16)>)> = self.entries.iter().filter(|e| e.vendor == vendor && e.device == device).map(|e| (e.place.clone(), e.subsystem)).collect();
            for (place, subsystem) in places {
                self.serve(&place, vendor, device, subsystem, Why::Asked);
            }
        }
    }

    /// Убрать пакет-драйвер по просьбе человека.
    fn remove_package(&mut self, name: &str) {
        if !fpk::is_safe_component(name) {
            return;
        }
        let Some(ids) = package_drives(name) else {
            println(&format!("drvd: {name} is not an installed driver package; not removing it"));
            return;
        };
        println(&format!("drvd: removing {name} at the person's request"));
        for at in 0..self.entries.len() {
            if self.entries[at].package == name {
                self.stop_driver(at);
            }
        }
        let code = wait(spawn(&format!("/bin/pkg remove {name}")));
        if code != 0 {
            println(&format!("drvd: pkg could not remove {name} ({code})"));
            return;
        }
        for id in &ids {
            remember(DECLINED, id);
        }
        for at in 0..self.entries.len() {
            if ids.contains(&self.entries[at].id()) {
                self.entries[at].package.clear();
                self.entries[at].version.clear();
                self.entries[at].driver.clear();
                self.set(at, State::Declined, "the person removed its driver");
            }
        }
        println(&format!(
            "drvd: {name} removed; its devices stay without a driver until asked (Device Manager -> find a driver)"
        ));
        self.compute_offers(true);
    }

    // -- Каталог ------------------------------------------------------------

    /// Освежить каталог драйверов, если пора (или если попросили).
    fn refresh_catalogue(&mut self, forced: bool) {
        let now_ms = uptime_ms();
        if !forced {
            // Ни одного устройства, которому пакет мог бы пригодиться, — в
            // сеть не ходим вовсе (правило стенда: устройство без драйвера в
            // сценарии с сетью отправляет `drvd` по адресам из `update.cfg`).
            if !self.entries.iter().any(|entry| entry.state != State::Declined) {
                return;
            }
            if self.catalogue_tried_ms != 0 && now_ms.saturating_sub(self.catalogue_tried_ms) < CATALOGUE_RETRY_MS {
                return;
            }
            let now = time_now();
            if self.catalogue_time != 0 && now >= self.catalogue_time && now - self.catalogue_time < CATALOGUE_TTL_S {
                return;
            }
            if !network_up() {
                return;
            }
        }
        if self.catalogue_task > 0 {
            return;
        }
        self.catalogue_tried_ms = now_ms.max(1);
        println("drvd: asking the repository for the driver catalogue");
        // Не ждём: сервер может молчать минутами, а наблюдатель тем временем
        // перезапускает драйверы (03.12: `driver-edu` пропустил перезапуск,
        // пока служба ждала каталог). Конец забирает `catalogue_done`.
        let task = spawn("/bin/sysupdate drivers");
        if task < 0 {
            println(&format!("drvd: cannot start sysupdate ({task})"));
            return;
        }
        self.catalogue_task = task;
    }

    /// Пришёл ли каталог, за которым пошёл `refresh_catalogue`.
    fn catalogue_done(&mut self) {
        if self.catalogue_task <= 0 {
            return;
        }
        let code = wait_now(self.catalogue_task);
        if code == ERR_AGAIN {
            return;
        }
        self.catalogue_task = 0;
        if code == 0 {
            self.catalogue_time = time_now().max(1);
        } else {
            println(&format!("drvd: the driver catalogue did not come ({code})"));
        }
        self.compute_offers(true);
        self.dirty = true;
    }

    /// Предложения каталога для устройств книги.
    fn compute_offers(&mut self, say: bool) {
        self.offers.clear();
        let Some(text) = read_text(CATALOGUE, osupdate::drivers::LIMIT) else {
            return;
        };
        let Ok(catalogue) = Catalogue::parse(&text) else {
            return;
        };
        let wanted = format!("arch={ARCH}");
        self.catalogue_count = text.lines().filter(|line| line.trim() == wanted).count();
        for entry in &self.entries {
            if self.offers.iter().any(|offer| offer.vendor == entry.vendor && offer.device == entry.device) {
                continue;
            }
            let Ok(record) = catalogue.find(entry.vendor, entry.device, entry.subsystem, ARCH) else {
                continue;
            };
            let kind = match installed(entry.vendor, entry.device, entry.subsystem) {
                Some(have) if !osupdate::newer(record.version, &have.version) => continue,
                Some(_) => "update",
                None => "install",
            };
            self.offers.push(Offer {
                vendor: entry.vendor,
                device: entry.device,
                package: record.package.to_string(),
                version: record.version.to_string(),
                kind,
            });
        }
        if say {
            println(&format!(
                "drvd: the driver catalogue offers {} driver(s) for the devices of this machine",
                self.offers.len()
            ));
            for offer in &self.offers {
                println(&format!(
                    "drvd: offer {} {} {} for {}",
                    offer.kind,
                    offer.package,
                    offer.version,
                    hex_id(offer.vendor, offer.device)
                ));
            }
        }
        self.dirty = true;
    }
}

// ---------------------------------------------------------------------------
// Просьба из оболочки и «что служба знает»
// ---------------------------------------------------------------------------

/// Оставить просьбу наблюдателю. Её исполнит служба от root; ответ — строки
/// `drvd:` в журнале и файл состояния.
fn ask(verb: &str, argument: Option<&str>) -> i64 {
    let name = match argument {
        Some(argument) => format!("{verb}-{}", argument.replace(':', "_")),
        None => verb.to_string(),
    };
    let path = format!("{ASK_DIR}/{name}");
    let fd = create(&path, 0o644);
    if fd < 0 && open(&path) < 0 {
        println(&format!("drvd: cannot leave the request in {ASK_DIR} ({fd}); is the service running?"));
        return 1;
    }
    if fd >= 0 {
        close(fd);
    }
    match argument {
        Some(argument) => println(&format!("drvd: asked the service to {verb} {argument}")),
        None => println(&format!("drvd: asked the service to {verb}")),
    }
    0
}

/// The drivers fetched together with the system update (23.12): when this
/// system is that version (or a newer one) they go to `/media`, where
/// [`Book::upgrade`] and every later search find them. An older system (the
/// update waits for the restart, or was rolled back) leaves them alone.
fn take_next() {
    let Some(wanted) = read_text(&format!("{NEXT}/version"), 64).map(|text| text.trim().to_string()) else { return };
    let system = read_text("/os-release", 1024)
        .and_then(|text| text.lines().find_map(|line| line.trim().strip_prefix("version=").map(|v| v.trim().to_string())))
        .unwrap_or_default();
    if system.is_empty() || osupdate::newer(&wanted, &system) {
        return;
    }
    let dir = open(NEXT);
    let mut files = Vec::new();
    let mut entry = Dirent::default();
    while dir >= 0 && readdir(dir, &mut entry) {
        if let Some(name) = entry.name().filter(|name| name.ends_with(".fpk")) {
            files.push(name.to_string());
        }
    }
    if dir >= 0 {
        close(dir);
    }
    for file in files {
        let from = format!("{NEXT}/{file}");
        let Some((package, version)) = file.strip_suffix(".fpk").and_then(|stem| stem.rsplit_once('-')) else { continue };
        // SAFETY: см. `MANIFEST`.
        let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
        if user_progs::medium::put(&from, package, version, buffer) {
            let _ = remove(&from);
            println(&format!("drvd: {file} of FossAi {wanted} is in /media"));
        } else {
            println(&format!("drvd: cannot put {file} into /media"));
            return;
        }
    }
    let _ = remove(&format!("{NEXT}/version"));
}

/// A driver whose closed part (`to=` of its `fetch.cfg`) is not on this
/// machine yet: started, it would only fall again and again (23.12).
fn closed_part_missing(package: &str) -> bool {
    let Some(text) = read_text(&format!("/opt/{package}/fetch.cfg"), 16 * 1024) else { return false };
    text.lines().filter_map(|line| line.trim().strip_prefix("to=")).any(|path| {
        let fd = open(path);
        if fd >= 0 {
            close(fd);
        }
        fd < 0
    })
}

/// Which package would serve a device (`drvd which`), without the device:
/// installed (driver program or firmware), on the medium, in the catalogue kept
/// on disk. 3 — none.
fn which(id: &str) -> i64 {
    // 21.12: `vvvv:dddd/ssss:ssss` - the card with this subsystem.
    let Some(drive) = Drive::parse(id) else {
        return usage();
    };
    let (vendor, device, subsystem) = (drive.vendor, drive.device, drive.subsystem);
    let id = drive.to_string();
    if devnames::support::closed_only(vendor, device, subsystem) {
        println(&format!("drvd: {id}: no open driver runs this card (only the closed Broadcom wl)"));
    }
    let mut any = false;
    if let Some(found) = installed(vendor, device, subsystem) {
        println(&format!("drvd: {id}: installed {} {} (driver /opt/{}/{})", found.package, found.version, found.package, found.driver));
        any = true;
    }
    if let Some(found) = firmware_package(vendor, device, subsystem) {
        println(&format!("drvd: {id}: installed {} {} (firmware for the kernel driver)", found.package, found.version));
        any = true;
    }
    if let Some(file) = on_media(vendor, device, subsystem) {
        println(&format!("drvd: {id}: on the medium {file}"));
        any = true;
    }
    if let Some((package, version)) = catalogue_entry(vendor, device, subsystem) {
        println(&format!("drvd: {id}: in the driver catalogue: {package} {version}"));
        any = true;
    }
    if !any {
        println(&format!(
            "drvd: {id}: no package for it here (installed, the medium {}, the catalogue on disk)",
            user_progs::medium::WHERE
        ));
        return 3;
    }
    0
}

fn status() -> i64 {
    match read_text(STATUS, 64 * 1024) {
        Some(text) => {
            for line in text.lines().filter(|line| !line.starts_with('#')) {
                println(&format!("drvd: {}", line.replace('\t', " ")));
            }
            0
        }
        None => {
            println("drvd: no status yet (/var/lib/drvd/status)");
            1
        }
    }
}

// ---------------------------------------------------------------------------
// Шина, сеть, пакеты
// ---------------------------------------------------------------------------

/// Строка переписи PCI.
struct OnBus {
    place: String,
    vendor: u16,
    device: u16,
    driver: String,
    state: String,
    /// The class in words (`network controller`).
    what: String,
    /// The ninth field (11.12); `None` - `-` (bridges, fakes without one).
    subsystem: Option<(u16, u16)>,
}

impl OnBus {
    /// Does the device need a package: no driver at all, or a built-in
    /// driver waiting for its firmware.
    fn wants_package(&self) -> bool {
        (self.driver == "-" && self.state == "none") || self.state == "firmware"
    }
}

fn census() -> Vec<OnBus> {
    let mut buffer = vec![0u8; CENSUS_LIMIT];
    let got = devices(&mut buffer);
    let text = core::str::from_utf8(&buffer[..(got.max(0) as usize).min(buffer.len())]).unwrap_or("");
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            if fields.next()? != "pci" {
                return None;
            }
            let place = fields.next()?;
            let (vendor, device) = parse_drive(fields.next()?)?;
            let what = fields.next()?;
            let driver = fields.next()?;
            let state = fields.next()?;
            // Interrupt, origin, then the subsystem (21.12: `drives` entries
            // with one).
            let subsystem = fields.nth(2).and_then(parse_drive);
            Some(OnBus {
                place: place.to_string(),
                vendor,
                device,
                driver: driver.to_string(),
                state: state.to_string(),
                what: what.to_string(),
                subsystem,
            })
        })
        .collect()
}

/// Есть ли у сети адрес прямо сейчас.
fn network_up() -> bool {
    let mut info = NetInfo::default();
    netinfo(&mut info) >= 0 && has_card(&info) && usable(&info)
}

/// A network card, not the loopback a machine without one has (21.12: the
/// kernel answers `present` for `lo` too, with a zero MAC - and the boot pass
/// waited a minute for its address on every device without a driver).
fn has_card(info: &NetInfo) -> bool {
    info.present != 0 && info.mac != [0u8; 6]
}

/// Годится ли адрес, чтобы спрашивать сеть: не петля (`lo` есть и у машины без
/// карты — 03.12 служба пошла за каталогом с `-net none`) и со шлюзом.
fn usable(info: &NetInfo) -> bool {
    info.address != 0 && info.gateway != 0 && info.address >> 24 != 127 && info.address & 0xFF != 127
}

/// Есть ли сеть, у которой можно что-то спросить; карта есть, а адреса ещё
/// нет — подождать аренды не дольше `wait_ms`.
fn network_ready(wait_ms: u64, before_waiting: impl FnOnce()) -> bool {
    let mut info = NetInfo::default();
    if netinfo(&mut info) < 0 || !has_card(&info) {
        return false;
    }
    if usable(&info) {
        return true;
    }
    if wait_ms == 0 {
        return false;
    }
    before_waiting();
    println("drvd: waiting for the network to get an address");
    let deadline = uptime_ms() + wait_ms;
    while uptime_ms() < deadline {
        sleep_ms(500);
        if netinfo(&mut info) >= 0 && usable(&info) {
            return true;
        }
    }
    false
}

/// Найденный драйвер: пакет, его версия и путь программы внутри него.
struct Found {
    package: String,
    version: String,
    driver: String,
}

/// Разобрать запись реестра — сохранённый манифест без контейнера; заголовок
/// здесь только ради разбора (так же читает реестр `pkg`).
fn with_registry<T>(file: &str, body: impl FnOnce(&Manifest<'_>) -> Option<T>) -> Option<T> {
    let path = format!("{REGISTRY}/{file}");
    let fd = open(&path);
    if fd < 0 {
        return None;
    }
    // SAFETY: см. `MANIFEST`.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
    let mut filled = 0usize;
    while filled < buffer.len() {
        let got = read(fd, &mut buffer[filled..]);
        if got <= 0 {
            break;
        }
        filled += got as usize;
    }
    close(fd);
    let header = Header {
        kind: Kind::Package,
        manifest_len: filled as u32,
        payload_len: 0,
        manifest_crc: fpk::crc32(&buffer[..filled]),
        payload_crc: 0,
        signature_algorithm: 0,
        signature_len: 0,
        signature: [0u8; fpk::SIGNATURE_SIZE],
    };
    let manifest = Manifest::parse(&header, &buffer[..filled]).ok()?;
    body(&manifest)
}

/// Имена файлов реестра.
fn registry_files() -> Vec<String> {
    let dir = open(REGISTRY);
    if dir < 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut entry = Dirent::default();
    while readdir(dir, &mut entry) {
        if let Some(file) = entry.name().filter(|file| file.ends_with(".pkg")) {
            out.push(file.to_string());
        }
    }
    close(dir);
    out
}

/// Установленный пакет, который обслуживает устройство.
///
/// 21.12: a developer package `ddk-*` (`ddk run`, the DDK) goes first while
/// the driver developer mode is on (`/etc/ddk.cfg devmode=1`) and is never
/// started when it is off.
fn installed(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> Option<Found> {
    let mut files = registry_files();
    let developer = devmode_on();
    files.retain(|file| developer || !file.starts_with("ddk-"));
    files.sort_by_key(|file| !file.starts_with("ddk-"));
    files.into_iter().find_map(|file| {
        let name = file.strip_suffix(".pkg")?.to_string();
        with_registry(&file, |manifest| {
            if !user_progs::medium::serves(manifest, vendor, device, subsystem) {
                return None;
            }
            let driver = manifest.field("driver")?;
            Some(Found {
                package: name,
                version: manifest.version().unwrap_or("?").to_string(),
                driver: driver.to_string(),
            })
        })
    })
}

/// Installed firmware package (`firmware=`, no `driver=`) for the device.
fn firmware_package(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> Option<Found> {
    registry_files().into_iter().find_map(|file| {
        let name = file.strip_suffix(".pkg")?.to_string();
        with_registry(&file, |manifest| {
            if !user_progs::medium::serves(manifest, vendor, device, subsystem) {
                return None;
            }
            manifest.field("firmware")?;
            Some(Found { package: name, version: manifest.version().unwrap_or("?").to_string(), driver: String::new() })
        })
    })
}

/// Какие устройства называет установленный пакет; `None` — пакета нет или он
/// не драйвер (тогда служба его не трогает).
fn package_drives(name: &str) -> Option<Vec<String>> {
    let ids: Vec<String> = with_registry(&format!("{name}.pkg"), |manifest| {
        let mut ids: Vec<String> = manifest.drives().flatten().map(|drive| hex_id(drive.vendor, drive.device)).collect();
        ids.dedup();
        Some(ids)
    })?;
    (!ids.is_empty()).then_some(ids)
}

/// Запись проверенного каталога на диске для устройства: пакет и версия.
fn catalogue_entry(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> Option<(String, String)> {
    let text = read_text(CATALOGUE, osupdate::drivers::LIMIT)?;
    let catalogue = Catalogue::parse(&text).ok()?;
    let record = catalogue.find(vendor, device, subsystem, ARCH).ok()?;
    Some((record.package.to_string(), record.version.to_string()))
}

/// Пакет на носителе, который обслуживает устройство, - полный путь файла
/// (`/media/ldhost-net-1.0.fpk`, в Live - `/iso-usb/FREEOS/PKG/LDHOSTNT.FPK`).
/// Места и выбор из одинаковых - `user_progs::medium` (13.12).
fn on_media(vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> Option<String> {
    // SAFETY: см. `MANIFEST`.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
    // 23.12: a non-free one (Broadcom wl) is never installed by the service:
    // its licence is the person's to accept.
    user_progs::medium::packages(buffer, |_, manifest| {
        manifest.field("nonfree") != Some("yes") && user_progs::medium::serves(manifest, vendor, device, subsystem)
    })
    .into_iter()
    .next()
    .map(|package| package.path)
}

// ---------------------------------------------------------------------------
// Мелочи
// ---------------------------------------------------------------------------

fn hex_id(vendor: u16, device: u16) -> String {
    format!("{vendor:04x}:{device:04x}")
}

/// `linux-vvvv_dddd` / `native-vvvv_dddd` (13.12): which driver takes a card
/// that has both - the built-in one of the kernel or the Linux one of an
/// installed package (`ldhost`). Kept in `/etc/drivers.cfg`
/// (`devnames::choice`); the kernel reads it at boot, so it takes effect
/// after a restart.
fn choose_driver(argument: &str, linux: bool) {
    let Some((vendor, device)) = parse_drive(argument) else {
        println(&format!("drvd: '{argument}' is not vendor:device"));
        return;
    };
    let id = hex_id(vendor, device);
    // The package may still be on the medium (13.12: `ldhost-net` lies in
    // `/media` or on the Live medium until the card first needs it).
    let subsystem = census().into_iter().find(|found| found.vendor == vendor && found.device == device).and_then(|found| found.subsystem);
    if linux && installed(vendor, device, subsystem).is_none() && on_media(vendor, device, subsystem).is_none() {
        println(&format!(
            "drvd: no driver package for {id}, neither installed nor on the medium; the built-in driver stays"
        ));
        return;
    }
    let old = read_text(devnames::choice::PATH, 16 * 1024).unwrap_or_default();
    let mut text = String::new();
    let _ = devnames::choice::set(&old, (vendor, device), linux, &mut text);
    if write_text(devnames::choice::PATH, &text) {
        println(&format!(
            "drvd: {id} takes the {} driver after a restart ({})",
            if linux { "Linux" } else { "built-in" },
            devnames::choice::PATH
        ));
    } else {
        println(&format!("drvd: cannot write {}", devnames::choice::PATH));
    }
}

/// «3 min», «2 h» — для строк журнала.
fn span(seconds: u64) -> String {
    match seconds {
        0..120 => format!("{seconds} s"),
        120..7200 => format!("{} min", seconds / 60),
        _ => format!("{} h", seconds / 3600),
    }
}

fn read_text(path: &str, limit: usize) -> Option<String> {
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
    String::from_utf8(out).ok()
}

/// Записать файл целиком: во временный рядом и переименовать — читающий
/// (диспетчер устройств, «Параметры») не застанет половину.
fn write_text(path: &str, text: &str) -> bool {
    let fresh = format!("{path}.new");
    let _ = remove(&fresh);
    let fd = create(&fresh, 0o644);
    if fd < 0 {
        return false;
    }
    let bytes = text.as_bytes();
    let mut done = 0usize;
    while done < bytes.len() {
        let wrote = write(fd, &bytes[done..]);
        if wrote <= 0 {
            close(fd);
            let _ = remove(&fresh);
            return false;
        }
        done += wrote as usize;
    }
    close(fd);
    if rename(&fresh, path) >= 0 {
        return true;
    }
    let _ = remove(path);
    rename(&fresh, path) >= 0
}

/// Время записи `id` в списке (`vvvv:dddd время` построчно).
fn listed(path: &str, id: &str) -> Option<u64> {
    let text = read_text(path, 16 * 1024)?;
    text.lines().find_map(|line| {
        let (key, when) = line.trim().split_once(' ').unwrap_or((line.trim(), "0"));
        (key == id).then(|| when.trim().parse().unwrap_or(0))
    })
}

/// Записать `id` в список с нынешним временем (прежняя запись заменяется).
fn remember(path: &str, id: &str) {
    let mut lines: Vec<String> = read_text(path, 16 * 1024)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.trim().is_empty() && line.split(' ').next() != Some(id))
        .map(String::from)
        .collect();
    lines.push(format!("{id} {}", time_now()));
    let _ = write_text(path, &(lines.join("\n") + "\n"));
}

/// Убрать `id` из списка.
fn forget(path: &str, id: &str) {
    let Some(text) = read_text(path, 16 * 1024) else { return };
    let lines: Vec<&str> =
        text.lines().filter(|line| !line.trim().is_empty() && line.split(' ').next() != Some(id)).collect();
    if lines.len() != text.lines().filter(|line| !line.trim().is_empty()).count() {
        let _ = write_text(path, &(lines.join("\n") + "\n"));
    }
}
