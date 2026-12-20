//! Полезная нагрузка: то, что установщик переносит на целевой диск.
//!
//! Файлы лежат на том же носителе, с которого запущен установщик, в каталоге
//! `\FREEOS`. Том открывается по загруженному образу, а не перебором носителей:
//! на машине с несколькими ESP так гарантированно берётся комплект «из той же
//! коробки», что и сам установщик (та же причина и тот же приём, что в
//! загрузчике).
//!
//! # Почему размеры узнаются заранее, а содержимое — нет
//!
//! Образ RAM-диска — сорок мегабайт. Держать его в памяти всё время работы
//! установщика незачем: он нужен ровно на время одной записи. А вот **размеры**
//! нужны на первом же экране: без них нельзя ни проверить, что носитель
//! комплектный, ни сказать, поместится ли система на выбранный диск. Отсюда
//! разделение: [`probe`] спрашивает у файловой системы размеры, [`Payload::read`]
//! читает файл в память непосредственно перед записью.

use alloc::string::ToString;
use alloc::vec::Vec;

use uefi::boot::{self, ScopedProtocol};
use uefi::proto::media::file::{Directory, File, FileAttribute, FileInfo, FileMode, FileType};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::{CStr16, Status, cstr16};

use crate::disks::{self, UefiDisk};
use crate::logln;
use disk::iso9660;

/// Имя загрузчика в стандартном пути removable media.
///
/// Единственная арх-специфичная строка в установщике: всё остальное обязано
/// быть общим для `x86_64-unknown-uefi` и `aarch64-unknown-uefi`.
pub const BOOT_FILE: &str = if cfg!(target_arch = "x86_64") {
    "BOOTX64.EFI"
} else {
    "BOOTAA64.EFI"
};

/// `BOOT_FILE` схлопывается в вариант ARM на любой третьей архитектуре,
/// поэтому сборка под неё запрещена явно.
const _: () = assert!(
    cfg!(target_arch = "x86_64") || cfg!(target_arch = "aarch64"),
    "installer supports only the x86_64-unknown-uefi and aarch64-unknown-uefi targets"
);

/// Один переносимый файл.
pub struct Item {
    /// Путь на установочном носителе.
    source: &'static CStr16,
    /// Путь назначения, разделитель — `/`. Куда именно он ведёт, решает
    /// [`Item::what`]: система едет на ESP, программы — на корневой раздел.
    pub target: &'static str,
    /// Что это, для показа человеку.
    pub what: What,
    pub size: u64,
}

/// Роль файла в системе.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum What {
    Bootloader,
    Kernel,
    Initrd,
    /// Пользовательская программа. Едет в `/bin` корневого раздела, а не на
    /// ESP: программу запускает система, а не прошивка, и лежать ей полагается
    /// там, где есть права.
    Program,
    /// Доверенные ключи обновления. Едут в корень как `/os-keys`: они
    /// описывают **образ**, а не машину, и заменяются вместе с ним.
    Keys,
    /// Эталонные настройки. Едут в корневой образ, в
    /// `/usr/share/defaults/etc/`, и по той же причине, что ключи: умолчание
    /// принадлежит образу. На разделе состояния ему не место — обновление до
    /// него не дотягивается, и служба, дописанная в новой версии, не
    /// запустилась бы ни на одной обновившейся машине.
    Defaults,
    /// Образцовый пакет `.fpk`. Едет в `/media` корневого раздела — туда же,
    /// куда его положил бы человек, подключив носитель, с которого пакет
    /// пришёл. Отсутствие пакетов установку не срывает: система без них
    /// работает, просто ставить нечего.
    Package,
}

impl What {
    /// Едет ли файл на корневой раздел (а не на ESP).
    #[must_use]
    pub const fn on_root(self) -> bool {
        matches!(self, What::Program | What::Keys | What::Defaults | What::Package)
    }
}

/// Открытый установочный носитель вместе с описью.
pub struct Payload {
    src: Source,
    pub items: Vec<Item>,
    /// The `.FZC` container being read (stage 3): its index and the inflater
    /// are kept between the 4 MiB steps of one package.
    packed: Option<(alloc::string::String, fzc::Reader)>,
}

/// Where the files come from (ISO plan, stage 2).
enum Source {
    /// The ISO 9660 volume of the boot medium, read through BlockIo: the heavy
    /// payload of a hybrid ISO lives there, not on the small ESP (the firmware
    /// shows the El Torito ESP of a CD as a window of ~128 MiB).
    Iso(iso9660::Reader<UefiDisk>),
    /// The FAT volume of the image the installer started from (the old `.img`
    /// medium and the fallback).
    Fs { root: Directory, _fs: ScopedProtocol<SimpleFileSystem> },
}

/// Отказ при подготовке или чтении.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Том, с которого запущен установщик, недоступен.
    NoVolume,
    /// Файла нет — установочный носитель собран неполно.
    Missing(What),
    /// Файл есть, но прочитать его не удалось.
    Unreadable(What),
    /// Не хватило памяти под содержимое файла.
    NoMemory(What),
}

impl What {
    /// Ключ, по которому этот файл называют в журнале.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            What::Bootloader => "bootloader",
            What::Kernel => "kernel",
            What::Initrd => "initrd",
            What::Program => "program",
            What::Package => "package",
            What::Keys => "update keys",
            What::Defaults => "default settings",
        }
    }
}

/// Открыть установочный носитель и снять опись.
pub fn probe() -> Result<Payload, Error> {
    let mut src = match find_iso() {
        Some(reader) => Source::Iso(reader),
        None => {
            let mut fs = boot::get_image_file_system(boot::image_handle()).map_err(|err| {
                logln!("[payload] no SimpleFileSystem on the boot device: {err:?}");
                Error::NoVolume
            })?;
            let root = fs.open_volume().map_err(|err| {
                logln!("[payload] cannot open the volume root: {err:?}");
                Error::NoVolume
            })?;
            Source::Fs { root, _fs: fs }
        }
    };

    // Пути на носителе и пути на целевом ESP различаются намеренно. На
    // носителе загрузчик лежит в `\FREEOS`, потому что стандартный путь
    // `\EFI\BOOT\BOOT*.EFI` занят самим установщиком — прошивка запускает
    // именно его. На целевом диске всё встаёт по своим местам.
    let sources: [(&'static CStr16, &'static str, What); 3] = [
        (
            if cfg!(target_arch = "x86_64") {
                cstr16!("\\FREEOS\\BOOTX64.EFI")
            } else {
                cstr16!("\\FREEOS\\BOOTAA64.EFI")
            },
            if cfg!(target_arch = "x86_64") {
                "EFI/BOOT/BOOTX64.EFI"
            } else {
                "EFI/BOOT/BOOTAA64.EFI"
            },
            What::Bootloader,
        ),
        (cstr16!("\\FREEOS\\KERNEL.ELF"), "kernel.elf", What::Kernel),
        (cstr16!("\\FREEOS\\INITRD.IMG"), "initrd.img", What::Initrd),
    ];

    let mut items = Vec::new();
    for (source, target, what) in sources {
        let size = stat(&mut src, source, what)?;
        logln!("[payload] {} {source}: {size} bytes", what.tag());
        items.push(Item { source, target, what, size });
    }

    // Программы. Их отсутствие установку не срывает: система без `/bin`
    // загрузится и будет работать, просто запускать ей будет нечего. Прервать
    // из-за них установку значило бы оценить программы дороже учётной записи и
    // настроек, ради которых всё и затевалось.
    for (source, target) in PROGRAMS {
        match stat(&mut src, source, What::Program) {
            Ok(size) => {
                logln!("[payload] program {source}: {size} bytes");
                items.push(Item { source, target, what: What::Program, size });
            }
            Err(_) => logln!("[payload] program {source} is missing; /bin will lack it"),
        }
    }

    // Ключи обновления. Их отсутствие установку не срывает — система без них
    // работает, просто обновиться не сможет, и скажет об этом словами.
    match stat(&mut src, cstr16!("\\FREEOS\\OSKEYS"), What::Keys) {
        Ok(size) => {
            logln!("[payload] update keys: {size} bytes");
            items.push(Item {
                source: cstr16!("\\FREEOS\\OSKEYS"),
                target: "os-keys",
                what: What::Keys,
                size,
            });
        }
        Err(_) => logln!("[payload] no update keys on the medium; the system will refuse updates"),
    }

    // Эталонные настройки. Их отсутствие установку не срывает: система без
    // описания служб загрузится и скажет, что супервизировать нечего.
    for (source, target) in DEFAULTS {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] default settings {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; that setting will have no default"),
        }
    }

    // Своя среда .NET (фаза N5a): базовая библиотека и образцы — файлы образа,
    // как и эталонные настройки, и ставятся тем же шагом.
    for (source, target) in DOTNET {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] .NET runtime file {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; /bin/dotnet will lack it"),
        }
    }

    // Образец сценария на Lua — тем же шагом и по той же причине, что настройки.
    for (source, target) in LUA {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] lua sample {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; /bin/lua will have no sample"),
        }
    }

    // Mono (фаза 60): образец и библиотеки классов — тем же шагом, что
    // настройки. Их отсутствие установку не срывает: без них не заработает
    // только `/bin/mono`, а там, где её не собирали, нет и её самой.
    for (source, target) in MONO.into_iter().chain(MONO_LIB) {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] mono file {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; /bin/mono will lack it"),
        }
    }

    // Шрифты (фаза 61) — тем же шагом. Без них не рисуется текст: ни у cairo,
    // ни у `System.Drawing`.
    for (source, target) in FONTS.into_iter().chain(SYSTEM_FONTS) {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] font {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; text will have no font"),
        }
    }

    // Темы значков (22.11). Без них стол рисует вшитую тему по умолчанию.
    for (source, target) in ICONS {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] icon theme {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; only the built-in icon theme will be there"),
        }
    }

    // Галерея обоев (22.11). Без неё в «Фоне» — только вшитые обои FossAi.
    for (source, target) in WALLS {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] wallpaper {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; the wallpaper gallery will be shorter"),
        }
    }

    // Сайт по умолчанию. Его отсутствие установку не срывает: сервер без
    // страницы отвечает `404`, и это честнее несостоявшейся установки.
    for (source, target) in SITE {
        match stat(&mut src, source, What::Defaults) {
            Ok(size) => {
                logln!("[payload] site file {source}: {size} bytes");
                items.push(Item { source, target, what: What::Defaults, size });
            }
            Err(_) => logln!("[payload] {source} is missing; /bin/httpd will have no page"),
        }
    }

    for (source, target) in PACKAGES {
        match stat(&mut src, source, What::Package) {
            Ok(size) => {
                logln!("[payload] package {source}: {size} bytes");
                items.push(Item { source, target, what: What::Package, size });
            }
            Err(_) => logln!("[payload] package {source} is missing; /media will lack it"),
        }
    }

    Ok(Payload { src, items, packed: None })
}

/// Пользовательские программы на носителе и их имена в `/bin`.
///
/// Список обязан совпадать с `USER_PROGRAMS` в `xtask/src/build.rs` — это тот
/// же комплект, разложенный по носителю. Расхождение не остаётся незамеченным:
/// установленная система без `/bin/perms` валит сценарий `installed` на стенде.
///
/// Длина массива написана числом, и это ловушка, которая уже сработала: в фазе
/// 37 её увеличили до 22, а строки для `echoc` и `sshd` не дописали. Установщик
/// после этого **перестал собираться** — и это лучший исход из возможных,
/// потому что собравшийся установщик поставил бы систему без `/bin/sshd`, а
/// узналось бы это только по не запустившейся службе.
/// Ловушка сработала второй раз, и на этот раз молча.
///
/// В фазах 47b и 47c монитор системы и файловый менеджер уехали из ядра в
/// программы (`sysmon`, `files`), а сюда их дописать забыли — вместе с `posix`
/// и `winshow`. Установщик при этом **собрался**: длина массива совпадала с его
/// содержимым, а с `USER_PROGRAMS` её никто не сверял. В итоге установленная
/// система оставалась без файлового менеджера и без монитора: значок «Файлы» на
/// столе показывал бы окно, которое не открывается.
///
/// Нашлось это в фазе 48a — сценарием, который просто перечислил `/bin`. Чтобы
/// третьего раза не было, `xtask` теперь **читает этот файл** и сверяет список с
/// `USER_PROGRAMS` по именам, а не по длине: см. `installer_ships_every_program`
/// в `xtask/src/build.rs`.
const PROGRAMS: [(&CStr16, &str); 91] = [
    // vDSO программ Linux (01.11.2026): время без входа в ядро. Не программа,
    // но едет тем же путём — так он есть и на установленной системе.
    (cstr16!("\\FREEOS\\BIN\\VDSO"), "vdso"),
    (cstr16!("\\FREEOS\\BIN\\HELLO"), "hello"),
    (cstr16!("\\FREEOS\\BIN\\CRASH"), "crash"),
    (cstr16!("\\FREEOS\\BIN\\PEEK"), "peek"),
    (cstr16!("\\FREEOS\\BIN\\PERMS"), "perms"),
    (cstr16!("\\FREEOS\\BIN\\COUNT"), "count"),
    (cstr16!("\\FREEOS\\BIN\\SPIN"), "spin"),
    (cstr16!("\\FREEOS\\BIN\\FOREVER"), "forever"),
    (cstr16!("\\FREEOS\\BIN\\NAP"), "nap"),
    (cstr16!("\\FREEOS\\BIN\\SAVE"), "save"),
    (cstr16!("\\FREEOS\\BIN\\WC"), "wc"),
    (cstr16!("\\FREEOS\\BIN\\LS"), "ls"),
    (cstr16!("\\FREEOS\\BIN\\ASK"), "ask"),
    (cstr16!("\\FREEOS\\BIN\\VEC"), "vec"),
    (cstr16!("\\FREEOS\\BIN\\MC"), "mc"),
    (cstr16!("\\FREEOS\\BIN\\PKG"), "pkg"),
    (cstr16!("\\FREEOS\\BIN\\INIT"), "init"),
    (cstr16!("\\FREEOS\\BIN\\SVCLOG"), "svclog"),
    (cstr16!("\\FREEOS\\BIN\\SVCBAD"), "svcbad"),
    (cstr16!("\\FREEOS\\BIN\\DHCP"), "dhcp"),
    (cstr16!("\\FREEOS\\BIN\\ECHOD"), "echod"),
    (cstr16!("\\FREEOS\\BIN\\ECHOC"), "echoc"),
    // Проверка сокетов-дескрипторов (фаза 65a).
    (cstr16!("\\FREEOS\\BIN\\SOCKFD"), "sockfd"),
    (cstr16!("\\FREEOS\\BIN\\SSHD"), "sshd"),
    // Файлы по SSH (фаза 38c). `sshd` запускает его от имени вошедшего; без
    // него подсистема `sftp` отвечает отказом.
    (cstr16!("\\FREEOS\\BIN\\SFTPSRV"), "sftp-server"),
    (cstr16!("\\FREEOS\\BIN\\CAT"), "cat"),
    // Имя на носителе короче настоящего: FAT здесь без длинных имён, а
    // `SYSUPDATE` — девять знаков. В `/bin` файл ложится полным именем.
    (cstr16!("\\FREEOS\\BIN\\SYSUPD"), "sysupdate"),
    (cstr16!("\\FREEOS\\BIN\\FETCH"), "fetch"),
    (cstr16!("\\FREEOS\\BIN\\MEMTEST"), "memtest"),
    (cstr16!("\\FREEOS\\BIN\\FILEMAP"), "filemap"),
    // Программа в шесть мегабайт данных (фаза 54): образ читается по
    // обращению, и на установленной системе это проверяется так же, как на
    // initrd.
    (cstr16!("\\FREEOS\\BIN\\BIG"), "big"),
    // Программа, переполняющая свой стек нарочно: канарейка стека (очередь
    // второго разбора, пункт 1) проверяется и на установленной системе.
    (cstr16!("\\FREEOS\\BIN\\SMASH"), "smash"),
    // Первая программа, написанная не на Rust. Собрана нашим набором из C
    // (фаза 45) и с точки зрения установщика ничем не отличается от остальных:
    // тот же ELF, то же место на носителе, то же имя в `/bin`. В этом половина
    // смысла фазы — чужой язык не должен требовать особого обращения.
    (cstr16!("\\FREEOS\\BIN\\CDEMO"), "cdemo"),
    // Программы с окнами — те, ради которых были фазы 47a-47c. Без них
    // установленная система показывает значок «Файлы», за которым ничего нет.
    (cstr16!("\\FREEOS\\BIN\\FILES"), "files"),
    (cstr16!("\\FREEOS\\BIN\\SYSMON"), "sysmon"),
    // Диспетчер задач (фаза С5) — тот, что в меню запуска и в трее.
    (cstr16!("\\FREEOS\\BIN\\TASKMGR"), "taskmgr"),
    // Диспетчер устройств (фаза С7).
    (cstr16!("\\FREEOS\\BIN\\DEVMGR"), "devmgr"),
    // Блокнот и калькулятор (фаза 70b).
    (cstr16!("\\FREEOS\\BIN\\NOTEPAD"), "notepad"),
    (cstr16!("\\FREEOS\\BIN\\CALC"), "calc"),
    (cstr16!("\\FREEOS\\BIN\\STUCK"), "stuck"),
    // Файл больше 4 ГиБ на btrfs (02.11) — проверяется как раз на
    // установленной системе.
    (cstr16!("\\FREEOS\\BIN\\BIGFILE"), "bigfile"),
    // Обрыв питания посреди фиксации btrfs (18.12, `btrfs-powercut`).
    (cstr16!("\\FREEOS\\BIN\\PWRCUT"), "pwrcut"),
    // Номеронабиратель (03.11): на телефоне — значок «Телефон» и трубка в доке.
    (cstr16!("\\FREEOS\\BIN\\PHONE"), "phone"),
    // Значки программ Windows из префиксов Proton: PNG -> FIMG (18.11, P12).
    (cstr16!("\\FREEOS\\BIN\\PNG2FIMG"), "png2fimg"),
    // Картинка в обои стола (22.11): JPEG/PNG/BMP/QOI -> QOI.
    (cstr16!("\\FREEOS\\BIN\\WALLCONV"), "wallconv"),
    // «Запись экрана» (22.11): имя на носителе в 8.3 — `SCRNREC`.
    (cstr16!("\\FREEOS\\BIN\\SCRNREC"), "screenrec"),
    // «Параметры значков рабочего стола» (24.11).
    (cstr16!("\\FREEOS\\BIN\\DESKICON"), "deskicon"),
    // «Сетевые учётные данные» (24.11): \\host\share с вводом имени и пароля.
    (cstr16!("\\FREEOS\\BIN\\NETLOGON"), "netlogon"),
    // «Фотографии»: просмотр фото (24.11).
    (cstr16!("\\FREEOS\\BIN\\PHOTOS"), "photos"),
    // Network Connections (ncpa.cpl, 25.11).
    (cstr16!("\\FREEOS\\BIN\\NCPA"), "ncpa"),
    // Microphone check for native programs, SOUND_MIC_* (28.11).
    (cstr16!("\\FREEOS\\BIN\\MICCHECK"), "miccheck"),
    // Remote desktop service, RDP (29.11).
    (cstr16!("\\FREEOS\\BIN\\RDPD"), "rdpd"),
    // Animation for the remote desktop measurements (12.12, scenario rdp-perf).
    (cstr16!("\\FREEOS\\BIN\\ANIM"), "anim"),
    // «Подключение к удалённому рабочему столу», RDP client (03.12, in main 11.12).
    (cstr16!("\\FREEOS\\BIN\\MSTSC"), "mstsc"),
    // Bug tracker client (29.11): `BUGREPT` on the medium, 8.3.
    (cstr16!("\\FREEOS\\BIN\\BUGREPT"), "bugreport"),
    // Окно «Открыть» / «Сохранить как» / «Выбор папки» для всех программ (20.11).
    (cstr16!("\\FREEOS\\BIN\\FILEDLG"), "filedlg"),
    // Системные инструменты (фаза П1/П2, 20.11) и «Администрирование» (П3):
    // в `USER_PROGRAMS` они были с 20.11, сюда их не дописали — установленная
    // система оставалась без них (ловит `installer_ships_every_program`).
    (cstr16!("\\FREEOS\\BIN\\RUN"), "run"),
    (cstr16!("\\FREEOS\\BIN\\CHARMAP"), "charmap"),
    (cstr16!("\\FREEOS\\BIN\\SYSINFO"), "sysinfo"),
    (cstr16!("\\FREEOS\\BIN\\EVENTLOG"), "eventlog"),
    (cstr16!("\\FREEOS\\BIN\\SERVICES"), "services"),
    (cstr16!("\\FREEOS\\BIN\\CLEANMGR"), "cleanmgr"),
    (cstr16!("\\FREEOS\\BIN\\ADMIN"), "admin"),
    (cstr16!("\\FREEOS\\BIN\\COMPMGMT"), "compmgmt"),
    (cstr16!("\\FREEOS\\BIN\\RESMON"), "resmon"),
    (cstr16!("\\FREEOS\\BIN\\STARTUP"), "startup"),
    (cstr16!("\\FREEOS\\BIN\\AUTORUN"), "autorun"),
    (cstr16!("\\FREEOS\\BIN\\CFGEDIT"), "cfgedit"),
    // Своя среда .NET (веха v0.7c, фаза N2).
    (cstr16!("\\FREEOS\\BIN\\DOTNET"), "dotnet"),
    (cstr16!("\\FREEOS\\BIN\\WINSHOW"), "winshow"),
    (cstr16!("\\FREEOS\\BIN\\POSIX"), "posix"),
    // Чужая библиотека, собранная нашим набором (фаза 46).
    (cstr16!("\\FREEOS\\BIN\\ZDEMO"), "zdemo"),
    // То же переполнение стека, что и `smash`, но на C: канарейку ставит
    // `clang`, а `__stack_chk_fail` — стартовый код `crt0.c`.
    (cstr16!("\\FREEOS\\BIN\\CSMASH"), "csmash"),
    (cstr16!("\\FREEOS\\BIN\\THREADS"), "threads"),
    // Память для чужой среды и потоки POSIX на C (фазы 56–57).
    (cstr16!("\\FREEOS\\BIN\\CMEM"), "cmem"),
    (cstr16!("\\FREEOS\\BIN\\CTHREADS"), "cthreads"),
    // Программа на std Rust (цель <арх>-unknown-freeos, 07.11.2026).
    (cstr16!("\\FREEOS\\BIN\\RSTD"), "rstd"),
    // Слой POSIX под чужую среду исполнения (фаза 58b).
    (cstr16!("\\FREEOS\\BIN\\CPOSIX"), "cposix"),
    (cstr16!("\\FREEOS\\BIN\\CNET"), "cnet"),
    // Звук из C (фаза 67f).
    (cstr16!("\\FREEOS\\BIN\\CSOUND"), "csound"),
    (cstr16!("\\FREEOS\\BIN\\CJIT"), "cjit"),
    (cstr16!("\\FREEOS\\BIN\\CDRAW"), "cdraw"),
    // SDL2 (фаза 68b) — едет, только если собран `cargo xtask thirdparty`.
    (cstr16!("\\FREEOS\\BIN\\CSDL"), "csdl"),
    // HTTPS из C через mbedTLS (фаза 65c) — едет, только если он собран.
    (cstr16!("\\FREEOS\\BIN\\CTLS"), "ctls"),
    // Служба, которая ищет драйвер устройству без драйвера (веха «драйверы», Д3).
    (cstr16!("\\FREEOS\\BIN\\DRVD"), "drvd"),
    // Веб-сервер (пункт 4 очереди второго разбора). Едет вместе со своим сайтом
    // (`SITE` ниже) и своими умолчаниями, но сам не запускается: службой он не
    // объявлен нарочно — машина, отвечающая на порт потому, что кто-то поставил
    // систему, отвечает на него без ведома хозяина.
    (cstr16!("\\FREEOS\\BIN\\HTTPD"), "httpd"),
    // Lua 5.4.9, собранная нашим набором из неправленых исходников (пункт 5
    // очереди второго разбора). Для установщика она ничем не отличается от
    // остальных: тот же ELF, то же место на носителе, то же имя в `/bin`.
    (cstr16!("\\FREEOS\\BIN\\LUA"), "lua"),
    // Рантайм Mono 6.14.1 (фаза 58b): едет, только если собран по рецепту
    // `ports/mono/configure.sh`, — как Lua без `cargo xtask thirdparty`.
    (cstr16!("\\FREEOS\\BIN\\MONO"), "mono"),
    // curl 8.23 (фаза 65d): HTTP и HTTPS из командной строки, корни — из
    // `/etc/ca.pem`. Едет, только если собран `cargo xtask thirdparty`.
    (cstr16!("\\FREEOS\\BIN\\CURL"), "curl"),
    // 7-Zip 26.06 (24.11): консольный `7zz` из исходников 7-zip.org — его
    // зовёт окно архиватора. Едет, только если собран (`xtask/src/sevenzip.rs`).
    (cstr16!("\\FREEOS\\BIN\\7ZZ"), "7zz"),
    // «Архиватор 7-Zip» — окно над `7zz` (24.11).
    (cstr16!("\\FREEOS\\BIN\\ARCHIVER"), "archiver"),
];

/// Эталонные настройки на носителе и их пути в корневом образе.
///
/// Список обязан совпадать с `PAYLOAD_DEFAULTS` в `xtask/src/arch.rs` — это тот
/// же комплект, разложенный по носителю. Расхождение видно не сразу: система
/// установится и заработает, а обнаружится пропажа тем, что нужная настройка не
/// имеет умолчания — то есть службой, которая не запустилась.
const DEFAULTS: [(&CStr16, &str); 5] = [
    (
        cstr16!("\\FREEOS\\DEF\\SERVICES"),
        "usr/share/defaults/etc/services",
    ),
    (
        cstr16!("\\FREEOS\\DEF\\UPDATE.CFG"),
        "usr/share/defaults/etc/update.cfg",
    ),
    // Корни, которым доверяет `sysupdate`, — фаза 39a. Без них система
    // установится и заработает, но запасной канал обновлений (GitHub, только
    // HTTPS) окажется недоступен, и сказано об этом будет вслух.
    (
        cstr16!("\\FREEOS\\DEF\\CA.PEM"),
        "usr/share/defaults/etc/ca.pem",
    ),
    // Настройки веб-сервера. Без них `/bin/httpd` работает на своих
    // умолчаниях, но человеку, открывшему `/etc`, нечего править.
    (
        cstr16!("\\FREEOS\\DEF\\HTTPD.CFG"),
        "usr/share/defaults/etc/httpd.cfg",
    ),
    // The bug tracker's address for `/bin/bugreport` (29.11). Without it the
    // program falls back to the same address compiled in.
    (
        cstr16!("\\FREEOS\\DEF\\BUGREP.CFG"),
        "usr/share/defaults/etc/bugreport.cfg",
    ),
];

/// Образец сценария на Lua и его путь в корневом образе.
///
/// Список обязан совпадать с `PAYLOAD_LUA` в `xtask/src/arch.rs`. Один файл, и
/// он не украшение: сценарий, лежащий в системе, — это то, на чём проверяют,
/// что язык в ней работает, не набирая программу руками в терминале.
const LUA: [(&CStr16, &str); 1] =
    [(cstr16!("\\FREEOS\\LUA\\DEMO.LUA"), "usr/share/lua/demo.lua")];

/// Образец сборки C# для Mono (фаза 60).
///
/// Список обязан совпадать с `PAYLOAD_MONO` в `xtask/src/arch.rs`.
const MONO: [(&CStr16, &str); 4] = [
    (cstr16!("\\FREEOS\\MONO\\HELLO.EXE"), "usr/share/mono/hello.exe"),
    // Фаза 61b: System.Drawing — рисует и сверяет точки картинки.
    (cstr16!("\\FREEOS\\MONO\\DRAWING.EXE"), "usr/share/mono/drawing.exe"),
    // Фаза 62: WinForms — форма с кнопкой, полем и флажком.
    (cstr16!("\\FREEOS\\MONO\\FORMS.EXE"), "usr/share/mono/forms.exe"),
    // Фаза 62b: всплывающие окна, перетаскивание, размер формы, главное меню.
    (cstr16!("\\FREEOS\\MONO\\POPUPS.EXE"), "usr/share/mono/popups.exe"),
];

/// Библиотеки классов Mono (фаза 60) — туда, где их ищет рантайм: mscorlib в
/// `4.5`, остальные сборки в GAC.
///
/// Список обязан совпадать с `MONO_BCL` в `xtask/src/cbuild.rs`. На носителе их
/// может не быть — там, где Mono не собиралась, нет и её самой.
const MONO_LIB: [(&CStr16, &str); 15] = [
    (cstr16!("\\FREEOS\\MONOLIB\\MSCORLIB.DLL"), "usr/lib/mono/4.5/mscorlib.dll"),
    // Фаза 66a: настройки рантайма (sysconfdir Mono — `/usr/lib`).
    (cstr16!("\\FREEOS\\MONOLIB\\MACHINE.CFG"), "usr/lib/mono/4.5/machine.config"),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSTEM.DLL"),
        "usr/lib/mono/gac/System/4.0.0.0__b77a5c561934e089/System.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSCORE.DLL"),
        "usr/lib/mono/gac/System.Core/4.0.0.0__b77a5c561934e089/System.Core.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSCONF.DLL"),
        "usr/lib/mono/gac/System.Configuration/4.0.0.0__b03f5f7f11d50a3a/System.Configuration.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSXML.DLL"),
        "usr/lib/mono/gac/System.Xml/4.0.0.0__b77a5c561934e089/System.Xml.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSSEC.DLL"),
        "usr/lib/mono/gac/System.Security/4.0.0.0__b03f5f7f11d50a3a/System.Security.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSNUM.DLL"),
        "usr/lib/mono/gac/System.Numerics/4.0.0.0__b77a5c561934e089/System.Numerics.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSDRAW.DLL"),
        "usr/lib/mono/gac/System.Drawing/4.0.0.0__b03f5f7f11d50a3a/System.Drawing.dll",
    ),
    // Фаза 62: WinForms и её ссылки.
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSWINF.DLL"),
        "usr/lib/mono/gac/System.Windows.Forms/4.0.0.0__b77a5c561934e089/System.Windows.Forms.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\ACCESS.DLL"),
        "usr/lib/mono/gac/Accessibility/4.0.0.0__b03f5f7f11d50a3a/Accessibility.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\MONOPSX.DLL"),
        "usr/lib/mono/gac/Mono.Posix/4.0.0.0__0738eb9f132ed756/Mono.Posix.dll",
    ),
    // Фаза 66a: на неё ссылается `HttpWebRequest`.
    (
        cstr16!("\\FREEOS\\MONOLIB\\MONOSEC.DLL"),
        "usr/lib/mono/gac/Mono.Security/4.0.0.0__0738eb9f132ed756/Mono.Security.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\MONOWEB.DLL"),
        "usr/lib/mono/gac/Mono.WebBrowser/4.0.0.0__0738eb9f132ed756/Mono.WebBrowser.dll",
    ),
    (
        cstr16!("\\FREEOS\\MONOLIB\\SYSSOAP.DLL"),
        "usr/lib/mono/gac/System.Runtime.Serialization.Formatters.Soap/4.0.0.0__b03f5f7f11d50a3a/System.Runtime.Serialization.Formatters.Soap.dll",
    ),
];

/// Шрифты (фаза 61). Список обязан совпадать с `FONTS` в `xtask/src/cbuild.rs`.
const FONTS: [(&CStr16, &str); 2] = [
    (cstr16!("\\FREEOS\\FONTS\\DEJAVU.TTF"), "usr/share/fonts/dejavu/DejaVuSans.ttf"),
    // Лицензия шрифта едет рядом с ним: этого она и требует.
    (cstr16!("\\FREEOS\\FONTS\\DEJAVU.TXT"), "usr/share/fonts/dejavu/DejaVu-LICENSE"),
];

/// Шрифты системы (02.11). Список обязан совпадать с `SYSTEM_FONTS` в
/// `xtask/src/cbuild.rs`.
const SYSTEM_FONTS: [(&CStr16, &str); 25] = [
    // Настройка fontconfig (фаза 61b) — в образе, а не в `/etc`; с 18.12 из
    // `assets/fonts` (обобщённые семейства).
    (cstr16!("\\FREEOS\\FONTS\\FONTS.CNF"), "usr/share/fontconfig/fonts.conf"),
    (cstr16!("\\FREEOS\\FONTS\\INTER.TTF"), "usr/share/fonts/fossai/Inter.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\INTEROFL.TXT"), "usr/share/fonts/fossai/Inter-OFL.txt"),
    (cstr16!("\\FREEOS\\FONTS\\JBMONO.TTF"), "usr/share/fonts/fossai/JetBrainsMono.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\JBMOFL.TXT"), "usr/share/fonts/fossai/JetBrainsMono-OFL.txt"),
    (cstr16!("\\FREEOS\\FONTS\\DVSANS.TTF"), "usr/share/fonts/fossai/DejaVuSans.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\DVMONO.TTF"), "usr/share/fonts/fossai/DejaVuSansMono.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\DVSERIF.TTF"), "usr/share/fonts/fossai/DejaVuSerif.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\DVLIC.TXT"), "usr/share/fonts/fossai/DejaVu-LICENSE.txt"),
    (cstr16!("\\FREEOS\\FONTS\\FIRACODE.TTF"), "usr/share/fonts/fossai/FiraCode.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\FIRAOFL.TXT"), "usr/share/fonts/fossai/FiraCode-OFL.txt"),
    (cstr16!("\\FREEOS\\FONTS\\SRCCODE.TTF"), "usr/share/fonts/fossai/SourceCodePro.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\SRCOFL.TXT"), "usr/share/fonts/fossai/SourceCodePro-OFL.txt"),
    (cstr16!("\\FREEOS\\FONTS\\NOTOSANS.TTF"), "usr/share/fonts/fossai/NotoSans.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\NOTOOFL.TXT"), "usr/share/fonts/fossai/NotoSans-OFL.txt"),
    (cstr16!("\\FREEOS\\FONTS\\NOTOMONO.TTF"), "usr/share/fonts/fossai/NotoSansMono.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\NOTOMOFL.TXT"), "usr/share/fonts/fossai/NotoSansMono-OFL.txt"),
    (cstr16!("\\FREEOS\\FONTS\\PLEXMONO.TTF"), "usr/share/fonts/fossai/IBMPlexMono-Regular.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\PLEXOFL.TXT"), "usr/share/fonts/fossai/IBMPlexMono-OFL.txt"),
    (cstr16!("\\FREEOS\\FONTS\\HACK.TTF"), "usr/share/fonts/fossai/Hack-Regular.ttf"),
    (cstr16!("\\FREEOS\\FONTS\\HACKLIC.TXT"), "usr/share/fonts/fossai/Hack-LICENSE.md"),
    (cstr16!("\\FREEOS\\FONTS\\UI125.FNT"), "usr/share/fonts/fossai/ui-125.fnt"),
    (cstr16!("\\FREEOS\\FONTS\\UI150.FNT"), "usr/share/fonts/fossai/ui-150.fnt"),
    (cstr16!("\\FREEOS\\FONTS\\UI175.FNT"), "usr/share/fonts/fossai/ui-175.fnt"),
    (cstr16!("\\FREEOS\\FONTS\\UI200.FNT"), "usr/share/fonts/fossai/ui-200.fnt"),
];

/// Страница, которую веб-сервер отдаёт по умолчанию, и её оформление.
///
/// Список обязан совпадать с `PAYLOAD_SITE` в `xtask/src/arch.rs`. Файлов два, и
/// второй не для красоты: страница со ссылкой на таблицу стилей — это проверка
/// того, что сервер отдаёт больше одного файла и берёт тип содержимого из
/// расширения имени.
/// Пачки тем значков (22.11). Список обязан совпадать с `PAYLOAD_ICONS` в
/// `xtask/src/arch.rs`.
const ICONS: [(&CStr16, &str); 4] = [
    (cstr16!("\\FREEOS\\ICONS\\GLOSSY.PAK"), "usr/share/icons/glossy.pak"),
    (cstr16!("\\FREEOS\\ICONS\\CRISP.PAK"), "usr/share/icons/crisp.pak"),
    (cstr16!("\\FREEOS\\ICONS\\SOFT.PAK"), "usr/share/icons/soft.pak"),
    (cstr16!("\\FREEOS\\ICONS\\VIVID.PAK"), "usr/share/icons/vivid.pak"),
];

/// Галерея обоев (22.11): картинки, миниатюры и подписи. Список обязан
/// совпадать с `PAYLOAD_WALLS` в `xtask/src/arch.rs`.
const WALLS: [(&CStr16, &str); 11] = [
    (cstr16!("\\FREEOS\\WALLS\\INDEX.TXT"), "usr/share/wallpapers/index.txt"),
    (cstr16!("\\FREEOS\\WALLS\\VALLEY.JPG"), "usr/share/wallpapers/valley.jpg"),
    (cstr16!("\\FREEOS\\WALLS\\VALLEY.TQI"), "usr/share/wallpapers/valley.thumb.qoi"),
    (cstr16!("\\FREEOS\\WALLS\\GALAXY.JPG"), "usr/share/wallpapers/galaxy.jpg"),
    (cstr16!("\\FREEOS\\WALLS\\GALAXY.TQI"), "usr/share/wallpapers/galaxy.thumb.qoi"),
    (cstr16!("\\FREEOS\\WALLS\\ORBIT.JPG"), "usr/share/wallpapers/orbit.jpg"),
    (cstr16!("\\FREEOS\\WALLS\\ORBIT.TQI"), "usr/share/wallpapers/orbit.thumb.qoi"),
    (cstr16!("\\FREEOS\\WALLS\\WAVES.JPG"), "usr/share/wallpapers/waves.jpg"),
    (cstr16!("\\FREEOS\\WALLS\\WAVES.TQI"), "usr/share/wallpapers/waves.thumb.qoi"),
    (cstr16!("\\FREEOS\\WALLS\\CRYSTAL.JPG"), "usr/share/wallpapers/crystal.jpg"),
    (cstr16!("\\FREEOS\\WALLS\\CRYSTAL.TQI"), "usr/share/wallpapers/crystal.thumb.qoi"),
];

const SITE: [(&CStr16, &str); 2] = [
    (cstr16!("\\FREEOS\\WWW\\INDEX.HTM"), "usr/share/httpd/index.html"),
    (cstr16!("\\FREEOS\\WWW\\STYLE.CSS"), "usr/share/httpd/style.css"),
];

/// Своя среда .NET на носителе и её пути в корневом образе (фаза N5a).
///
/// Список обязан совпадать с `PAYLOAD_DOTNET` в `xtask/src/arch.rs`. Без
/// базовой библиотеки `/bin/dotnet` на установленной системе не запускает
/// ничего.
const DOTNET: [(&CStr16, &str); 3] = [
    (cstr16!("\\FREEOS\\NET\\CORELIB.DLL"), "usr/share/dotnet/FreeOs.CoreLib.dll"),
    (cstr16!("\\FREEOS\\NET\\HELLO.DLL"), "usr/share/dotnet/samples/hello.dll"),
    (cstr16!("\\FREEOS\\NET\\FILES.DLL"), "usr/share/dotnet/samples/files.dll"),
];

/// Образцовые пакеты на носителе и их имена в `/media`.
///
/// Их отсутствие — не отказ: пакеты собирает `xtask`, и носитель, собранный без
/// них, остаётся годным установочным носителем.
const PACKAGES: [(&CStr16, &str); 35] = [
    (cstr16!("\\FREEOS\\PKG\\HELLO.FPK"), "hello-1.0.fpk"),
    (cstr16!("\\FREEOS\\PKG\\EXTRA.FPK"), "extra-1.0.fpk"),
    // Requires a package no medium carries: `pkg` refuses it (13.12).
    (cstr16!("\\FREEOS\\PKG\\ORPHAN.FPK"), "orphan-1.0.fpk"),
    // Программа WinForms пакетом (фаза N8).
    (cstr16!("\\FREEOS\\PKG\\WINFORMS.FPK"), "winforms-1.0.fpk"),
    // Драйвер-программа для учебной карты QEMU `edu` (веха «драйверы», Д1).
    (cstr16!("\\FREEOS\\PKG\\EDU.FPK"), "edu-1.0.fpk"),
    (cstr16!("\\FREEOS\\PKG\\EDUNODEV.FPK"), "edu-nodev-1.0.fpk"),
    (cstr16!("\\FREEOS\\PKG\\EDURAW.FPK"), "edu-raw-1.0.fpk"),
    // Firmware of the Qualcomm WCN7850 Wi-Fi card with its driver program
    // (03.12): `drvd` installs it from `/media` for `17cb:1107`; on the medium
    // only if `xtask` could fetch linux-firmware.
    (cstr16!("\\FREEOS\\PKG\\ATH12K.FPK"), "wifi-ath12k-1.0.fpk"),
    // Intel Wi-Fi firmware (03.12, 28.9 MB): `drvd` installs it from `/media`
    // for an Intel card (18.12: the installed system had none of it - scenario
    // `iwlwifi-package`); the live kernel reads it straight from the stick.
    (cstr16!("\\FREEOS\\PKG\\IWLWIFI.FPK"), "wifi-iwlwifi-20261124.fpk"),
    // The Linux driver host with the wired network drivers of Linux and their
    // firmware (13.12): `drvd` installs them from `/media` for a card the
    // kernel has no driver of its own for.
    (cstr16!("\\FREEOS\\PKG\\LDHOSTNT.FPK"), "ldhost-net-1.0.fpk"),
    (cstr16!("\\FREEOS\\PKG\\LDHNETFW.FPK"), "ldhost-net-firmware-20261124.fpk"),
    // The host with the Wi-Fi drivers of Linux (19.12): Realtek rtw88 cards,
    // Intel when `/etc/drivers.cfg` gives the card to the layer.
    (cstr16!("\\FREEOS\\PKG\\LDHOSTWF.FPK"), "ldhost-wifi-1.0.fpk"),
    // Its firmware other than Intel's (20.12: rtw88, ...).
    (cstr16!("\\FREEOS\\PKG\\LDHWIFFW.FPK"), "ldhost-wifi-firmware-20261124.fpk"),
    // Doom на SDL2 с данными Freedoom (фаза 68d) — едет, только если собран
    // `cargo xtask thirdparty`.
    (cstr16!("\\FREEOS\\PKG\\FREEDOOM.FPK"), "freedoom-0.13.fpk"),
    // SDL Sopwith (фаза 68f) — тоже только если собран.
    (cstr16!("\\FREEOS\\PKG\\SOPWITH.FPK"), "sopwith-2.9.0.fpk"),
    // NetSurf, лёгкий браузер (начато 03.11) — тоже только если собран.
    (cstr16!("\\FREEOS\\PKG\\NETSURF.FPK"), "netsurf-3.11.fpk"),
    // llama.cpp с моделью stories15M (фаза 70d) — тоже только если собран.
    (cstr16!("\\FREEOS\\PKG\\LLAMA.FPK"), "llama-0.7.0.fpk"),
    // Корень программ Linux из пакетов Debian (фаза 71b) — тоже только если собран.
    (cstr16!("\\FREEOS\\PKG\\DEBIAN.FPK"), "debian-12.fpk"),
    // Chromium без окна (фаза 71h) — тоже только если собран.
    (cstr16!("\\FREEOS\\PKG\\LINUXWEB.FPK"), "linuxweb-150.fpk"),
    // Java (JetBrains Runtime 25 из дистрибутива Rider) — тоже только если собран.
    (cstr16!("\\FREEOS\\PKG\\JBR.FPK"), "jbr-25.fpk"),
    // Wine 11 (фаза 71j) — тоже только если собран.
    (cstr16!("\\FREEOS\\PKG\\WINE.FPK"), "wine-11.fpk"),
    // GE-Proton (12.11) — только если собран и `FOSSAI_WITH_PROTON=1`.
    (cstr16!("\\FREEOS\\PKG\\PROTON.FPK"), "proton-11.fpk"),
    // Trackmania Nations Forever на Proton (12.11, шаг 8) — вместе с Proton.
    (cstr16!("\\FREEOS\\PKG\\TMNF.FPK"), "tmnf-2.11.fpk"),
    // Браузер OBSOS на движке Servo (N4–N7, 08.11.2026) — только если собран
    // Linux-хостом сборки (ports/servo/builder).
    (cstr16!("\\FREEOS\\PKG\\OBSOS.FPK"), "obsos-0.1.fpk"),
    // OBS Studio из Debian 13 (23.11.2026) — только если собран и
    // `FOSSAI_WITH_OBS=1`.
    (cstr16!("\\FREEOS\\PKG\\OBS.FPK"), "obs-30.fpk"),
    // VLC из Debian 13 (24.11.2026) — только если собран и `FOSSAI_WITH_VLC=1`.
    (cstr16!("\\FREEOS\\PKG\\VLC.FPK"), "vlc-3.0.fpk"),
    // Rupor, the Linux client of Roman's messenger (24.11.2026) - only if
    // built and `FOSSAI_WITH_RUPOR=1`.
    (cstr16!("\\FREEOS\\PKG\\RUPOR.FPK"), "rupor-1.9.50.fpk"),
    // Node.js 24 with npm, git and ripgrep for AI coding agents (29.11.2026)
    // - only if built and `FOSSAI_WITH_NODE=1`.
    (cstr16!("\\FREEOS\\PKG\\NODEJS.FPK"), "nodejs-24.fpk"),
    // Craft apps (29.11, the wizard's components): `xtask image` puts them on
    // the medium under `craft::esp_name`; the file name in `/media` is the
    // package name, which `pkg install pdfcraft` finds.
    (cstr16!("\\FREEOS\\PKG\\PDFCRAFT.FPK"), "pdfcraft.fpk"),
    (cstr16!("\\FREEOS\\PKG\\WORDCRAF.FPK"), "wordcraft.fpk"),
    (cstr16!("\\FREEOS\\PKG\\GRIDCRAF.FPK"), "gridcraft.fpk"),
    (cstr16!("\\FREEOS\\PKG\\MAILCRAF.FPK"), "mailcraft.fpk"),
    (cstr16!("\\FREEOS\\PKG\\CRAFTUPD.FPK"), "craftupd.fpk"),
    // Synthetic big file of the ISO tests (`FOSSAI_ISO_BIGTEST_MIB`, scenario
    // `iso-installer-big`): proves reads far beyond the firmware's 128 MiB
    // window of the El Torito ESP. Not on a real medium.
    (cstr16!("\\FREEOS\\PKG\\BIGTEST.FPK"), "bigtest-1.0.fpk"),
    (cstr16!("\\FREEOS\\PKG\\BIGRAND.FPK"), "bigrand-1.0.fpk"),
];

/// Размер файла по данным файловой системы.
fn stat(src: &mut Source, path: &CStr16, what: What) -> Result<u64, Error> {
    let root = match src {
        Source::Iso(reader) => {
            return match iso_find(reader, &path.to_string()) {
                Ok(Found::Plain(entry)) if !entry.dir => Ok(entry.size),
                Ok(Found::Packed(entry)) => {
                    let mut file = IsoFile { reader, entry: &entry };
                    match fzc::Reader::open(&mut file, 1) {
                        Ok(packed) => {
                            logln!(
                                "[payload] {path}: fzc container, {} bytes in {} bytes ({} chunks)",
                                packed.size(),
                                packed.container_len(),
                                packed.chunks()
                            );
                            Ok(packed.size())
                        }
                        Err(err) => {
                            logln!("[payload] {path}: {err}");
                            Err(Error::Unreadable(what))
                        }
                    }
                }
                Ok(_) => {
                    logln!("[payload] {path} is not a regular file");
                    Err(Error::Unreadable(what))
                }
                Err(disk::Error::NotFound) => {
                    logln!("[payload] {path} is missing from the install media");
                    Err(Error::Missing(what))
                }
                Err(err) => {
                    logln!("[payload] cannot look up {path}: {err}");
                    Err(Error::Unreadable(what))
                }
            };
        }
        Source::Fs { root, .. } => root,
    };
    let handle = match root.open(path, FileMode::Read, FileAttribute::empty()) {
        Ok(handle) => handle,
        Err(err) if err.status() == Status::NOT_FOUND => {
            logln!("[payload] {path} is missing from the install media");
            return Err(Error::Missing(what));
        }
        Err(err) => {
            logln!("[payload] cannot open {path}: {err:?}");
            return Err(Error::Unreadable(what));
        }
    };
    let Ok(FileType::Regular(mut file)) = handle.into_type() else {
        logln!("[payload] {path} is not a regular file");
        return Err(Error::Unreadable(what));
    };
    // Размер спрашивается у файловой системы, а не угадывается: читать «до
    // конца файла» через EFI_FILE_PROTOCOL без заранее выделенного буфера
    // нельзя.
    file.get_boxed_info::<FileInfo>()
        .map(|info| info.file_size())
        .map_err(|err| {
            logln!("[payload] cannot stat {path}: {err:?}");
            Error::Unreadable(what)
        })
}

/// Find the ISO 9660 volume of our installer medium among the firmware's block
/// devices (ISO plan, stage 2): a CD has 2048-byte blocks (the descriptor is
/// block 16), a hybrid ISO written to a stick or attached as a disk has 512
/// (block 64); the volume is ours when the application id says so. The medium
/// the installer started from wins; with two installer sticks the one whose
/// build number equals `\FREEOS\BUILD` of the boot volume is taken.
fn find_iso() -> Option<iso9660::Reader<UefiDisk>> {
    let boot_build = boot_volume_build();
    let mut best: Option<(u8, iso9660::Reader<UefiDisk>)> = None;
    for disk in disks::enumerate() {
        if !disk::sector_size_supported(disk.block_size) {
            continue;
        }
        let Some(device) = disks::open_shared(&disk) else { continue };
        let Ok(reader) = iso9660::Reader::open(device) else { continue };
        let application = reader.application().to_string();
        logln!(
            "[payload] ISO 9660 volume '{application}' on {} ({} B blocks){}",
            disk.bus,
            disk.block_size,
            if disk.is_install_media { ", boot medium" } else { "" }
        );
        if !(application.starts_with("FOSSAI INSTALLER") || application.starts_with("FOSSAI RELEASE")) {
            continue;
        }
        let same_build = boot_build.is_some_and(|build| application.ends_with(&build.to_string()));
        let rank = u8::from(disk.is_install_media) * 2 + u8::from(same_build);
        if best.as_ref().is_none_or(|(old, _)| rank > *old) {
            best = Some((rank, reader));
        }
    }
    best.map(|(_, reader)| reader)
}

/// The build number in `\FREEOS\BUILD` of the volume the installer loaded from.
fn boot_volume_build() -> Option<u32> {
    let mut fs = boot::get_image_file_system(boot::image_handle()).ok()?;
    let mut root = fs.open_volume().ok()?;
    let handle = root.open(cstr16!("\\FREEOS\\BUILD"), FileMode::Read, FileAttribute::empty()).ok()?;
    let FileType::Regular(mut file) = handle.into_type().ok()? else { return None };
    let mut buffer = [0u8; 16];
    let read = file.read(&mut buffer).ok()?;
    core::str::from_utf8(&buffer[..read]).ok()?.trim().parse().ok()
}

/// A file of the ISO tree: a plain file or (stage 3) an `.FZC` container that
/// stands in for a `.FPK` package.
enum Found {
    Plain(iso9660::Entry),
    Packed(iso9660::Entry),
}

/// Look `path` up; for `X.FPK` that is missing, `X.FZC` is the same package
/// compressed by the image builder.
fn iso_find(reader: &mut iso9660::Reader<UefiDisk>, path: &str) -> disk::Result<Found> {
    match reader.lookup(path) {
        Ok(entry) => Ok(Found::Plain(entry)),
        Err(disk::Error::NotFound) if path.len() > 4 && path.is_char_boundary(path.len() - 4) && path[path.len() - 4..].eq_ignore_ascii_case(".FPK") => {
            let packed = alloc::format!("{}.FZC", &path[..path.len() - 4]);
            reader.lookup(&packed).map(Found::Packed)
        }
        Err(err) => Err(err),
    }
}

/// The bytes of one ISO file as an `fzc` source.
struct IsoFile<'a> {
    reader: &'a mut iso9660::Reader<UefiDisk>,
    entry: &'a iso9660::Entry,
}

impl fzc::Source for IsoFile<'_> {
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> fzc::Result<()> {
        match self.reader.read_at(self.entry, offset, buf) {
            Ok(got) if got == buf.len() => Ok(()),
            _ => Err(fzc::Error::Io),
        }
    }
}

impl Payload {
    /// Fill `buf` from the ISO tree: the file at `path` from `offset`, in
    /// pieces of 4 MiB so the heartbeat can redraw the window between them.
    fn read_iso(&mut self, path: &CStr16, what: What, offset: u64, buf: &mut [u8]) -> Result<(), Error> {
        let Source::Iso(reader) = &mut self.src else { return Err(Error::NoVolume) };
        let key = path.to_string();
        let found = iso_find(reader, &key).map_err(|err| {
            logln!("[payload] cannot look up {path}: {err}");
            Error::Unreadable(what)
        })?;
        let mut done = 0usize;
        match found {
            Found::Plain(entry) => {
                while done < buf.len() {
                    let end = (done + (4 << 20)).min(buf.len());
                    let got = reader.read_at(&entry, offset + done as u64, &mut buf[done..end]).map_err(|err| {
                        logln!("[payload] cannot read {path} at {}: {err}", offset + done as u64);
                        Error::Unreadable(what)
                    })?;
                    if got == 0 {
                        logln!("[payload] short read of {path}: {} of {} bytes", offset + done as u64, entry.size);
                        return Err(Error::Unreadable(what));
                    }
                    done += got;
                    crate::activity::tick();
                }
            }
            Found::Packed(entry) => {
                let mut file = IsoFile { reader, entry: &entry };
                if self.packed.as_ref().is_none_or(|(name, _)| *name != key) {
                    let opened = fzc::Reader::open(&mut file, 1).map_err(|err| {
                        logln!("[payload] {path}: {err}");
                        Error::Unreadable(what)
                    })?;
                    self.packed = Some((key, opened));
                }
                let Some((_, packed)) = self.packed.as_mut() else { return Err(Error::Unreadable(what)) };
                while done < buf.len() {
                    // Pieces of a few chunks: the heartbeat redraws between
                    // them, inflating is the slow part now.
                    let end = (done + (4 << 20)).min(buf.len());
                    let got = packed.read_at(&mut file, offset + done as u64, &mut buf[done..end]).map_err(|err| {
                        logln!("[payload] cannot read {path} at {}: {err}", offset + done as u64);
                        Error::Unreadable(what)
                    })?;
                    if got == 0 {
                        logln!("[payload] short read of {path}: {} of {} bytes", offset + done as u64, packed.size());
                        return Err(Error::Unreadable(what));
                    }
                    done += got;
                    crate::activity::tick();
                }
            }
        }
        Ok(())
    }

    /// Лежит ли на носителе файл (метки вроде `\FREEOS\STATEEXT.CFG`).
    pub fn has(&mut self, path: &CStr16) -> bool {
        match &mut self.src {
            Source::Iso(reader) => iso_find(reader, &path.to_string()).is_ok(),
            Source::Fs { root, .. } => root.open(path, FileMode::Read, FileAttribute::empty()).is_ok(),
        }
    }

    /// The build number of the medium (`\FREEOS\BUILD`, written by `xtask`),
    /// zero when there is none (03.12): it goes into `/os-release`, so
    /// «О системе» of the installed system says `0.9.1160`, not `0.9`.
    pub fn build_number(&mut self) -> u32 {
        if let Source::Iso(reader) = &mut self.src {
            let Ok(entry) = reader.lookup("FREEOS/BUILD") else { return 0 };
            let mut buffer = [0u8; 16];
            let Ok(read) = reader.read_at(&entry, 0, &mut buffer) else { return 0 };
            return core::str::from_utf8(&buffer[..read]).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0);
        }
        let Source::Fs { root, .. } = &mut self.src else { return 0 };
        let Ok(handle) = root.open(cstr16!("\\FREEOS\\BUILD"), FileMode::Read, FileAttribute::empty()) else {
            return 0;
        };
        let Ok(FileType::Regular(mut file)) = handle.into_type() else {
            return 0;
        };
        let mut buffer = [0u8; 16];
        let Ok(read) = file.read(&mut buffer) else {
            return 0;
        };
        core::str::from_utf8(&buffer[..read]).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0)
    }

    /// Объём того, что ложится на ESP (загрузчик, ядро, образ RAM-диска).
    ///
    /// До 27.11 ESP размечался от всего комплекта, пакеты `.fpk` включая, —
    /// хотя они едут на корень: с Proton, TMNF и OBS на носителе ESP съедал
    /// гигабайты, а корень, которому они нужны, сжимался до переполнения.
    #[must_use]
    pub fn esp_bytes(&self) -> u64 {
        self.items.iter().filter(|item| !item.what.on_root()).map(|item| item.size).sum()
    }

    /// Длины файлов самой системы, что ложатся в слот (14.12): программы,
    /// эталоны, ключи - без пакетов `.fpk`.
    pub fn system_sizes(&self) -> impl Iterator<Item = u64> + '_ {
        self.items.iter().filter(|item| item.what.on_root() && item.what != What::Package).map(|item| item.size)
    }

    /// Длины выбранных пакетов `.fpk` - они едут на раздел состояния (14.12).
    pub fn package_sizes<'a>(&'a self, keep: &'a [bool]) -> impl Iterator<Item = u64> + 'a {
        self.items
            .iter()
            .enumerate()
            .filter(|(index, item)| item.what == What::Package && keep.get(*index).copied().unwrap_or(true))
            .map(|(_, item)| item.size)
    }

    /// Пункт описи пакета с таким именем в `/media` (`obsos-0.1.fpk`).
    #[must_use]
    pub fn package(&self, name: &str) -> Option<usize> {
        self.items.iter().position(|item| item.what == What::Package && item.target == name)
    }

    /// Прочитать файл целиком.
    pub fn read(&mut self, index: usize) -> Result<Vec<u8>, Error> {
        let item = self.items.get(index).ok_or(Error::NoVolume)?;
        let (path, what, size) = (item.source, item.what, item.size);

        if let Source::Iso(_) = &self.src {
            let len = usize::try_from(size).map_err(|_| Error::NoMemory(what))?;
            let mut data = Vec::new();
            data.try_reserve_exact(len).map_err(|_| {
                logln!("[payload] out of memory reading {} ({len} bytes)", what.tag());
                Error::NoMemory(what)
            })?;
            data.resize(len, 0);
            self.read_iso(path, what, 0, &mut data)?;
            return Ok(data);
        }
        let Source::Fs { root, .. } = &mut self.src else { return Err(Error::NoVolume) };
        let handle = root
            .open(path, FileMode::Read, FileAttribute::empty())
            .map_err(|err| {
                logln!("[payload] cannot reopen {path}: {err:?}");
                Error::Unreadable(what)
            })?;
        let Ok(FileType::Regular(mut file)) = handle.into_type() else {
            return Err(Error::Unreadable(what));
        };

        let len = usize::try_from(size).map_err(|_| Error::NoMemory(what))?;
        let mut data = Vec::new();
        // `try_reserve_exact`, а не `vec![0; len]`: сорок мегабайт под образ
        // ФС — отказ здесь совершенно реален, и он обязан быть сообщением на
        // экране, а не паникой посреди установки.
        data.try_reserve_exact(len).map_err(|_| {
            logln!("[payload] out of memory reading {} ({len} bytes)", what.tag());
            Error::NoMemory(what)
        })?;
        data.resize(len, 0);

        // In pieces of 4 MiB (06.12): one firmware call for the 40 MiB initrd
        // kept the window still for seconds; between the pieces the heartbeat
        // (`activity::tick`) can redraw it.
        let mut read = 0usize;
        while read < len {
            let end = (read + (4 << 20)).min(len);
            let got = file.read(&mut data[read..end]).map_err(|err| {
                logln!("[payload] cannot read {path}: {err:?}");
                Error::Unreadable(what)
            })?;
            if got == 0 {
                break;
            }
            read += got;
            crate::activity::tick();
        }
        if read != len {
            logln!("[payload] short read of {path}: {read} of {len} bytes");
            return Err(Error::Unreadable(what));
        }

        Ok(data)
    }

    /// Прочитать файл кусками по `chunk` байт и отдать каждый `sink` вместе со
    /// смещением (12.11.2026). Для пакетов больше памяти установщика: Proton —
    /// полтора гигабайта, а машине установщика хватает и 512 МиБ.
    pub fn read_chunks(
        &mut self,
        index: usize,
        chunk: usize,
        mut sink: impl FnMut(u64, &[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let item = self.items.get(index).ok_or(Error::NoVolume)?;
        let (path, what, size) = (item.source, item.what, item.size);
        if let Source::Iso(_) = &self.src {
            let mut buffer = Vec::new();
            buffer.try_reserve_exact(chunk).map_err(|_| Error::NoMemory(what))?;
            buffer.resize(chunk, 0);
            let mut offset = 0u64;
            while offset < size {
                let want = usize::try_from((size - offset).min(chunk as u64)).unwrap_or(chunk);
                self.read_iso(path, what, offset, &mut buffer[..want])?;
                sink(offset, &buffer[..want])?;
                offset += want as u64;
            }
            return Ok(());
        }
        let Source::Fs { root, .. } = &mut self.src else { return Err(Error::NoVolume) };
        let handle = root
            .open(path, FileMode::Read, FileAttribute::empty())
            .map_err(|err| {
                logln!("[payload] cannot reopen {path}: {err:?}");
                Error::Unreadable(what)
            })?;
        let Ok(FileType::Regular(mut file)) = handle.into_type() else {
            return Err(Error::Unreadable(what));
        };
        let mut buffer = Vec::new();
        buffer.try_reserve_exact(chunk).map_err(|_| Error::NoMemory(what))?;
        buffer.resize(chunk, 0);
        let mut offset = 0u64;
        while offset < size {
            let want = usize::try_from((size - offset).min(chunk as u64)).unwrap_or(chunk);
            let read = file.read(&mut buffer[..want]).map_err(|err| {
                logln!("[payload] cannot read {path}: {err:?}");
                Error::Unreadable(what)
            })?;
            if read == 0 {
                logln!("[payload] short read of {path}: {offset} of {size} bytes");
                return Err(Error::Unreadable(what));
            }
            sink(offset, &buffer[..read])?;
            offset += read as u64;
        }
        Ok(())
    }
}
