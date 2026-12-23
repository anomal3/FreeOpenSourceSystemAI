//! `pkg` — установка пакетов и учёт установленного.
//!
//! # Почему это программа, а не команда оболочки
//!
//! Потому что установка пакета — не системная операция. Ей не нужен ни один
//! регистр устройства, ни один сектор мимо файловой системы и ни одно право
//! сверх тех, что есть у человека за терминалом: она читает файл и раскладывает
//! его содержимое по каталогам. Всё, что можно сделать снаружи ядра, делается
//! снаружи — и проверяется это тем, что `pkg` получает отказ в правах ровно
//! там, где его получил бы любой другой: попытка поставить пакет в каталог, к
//! которому нет доступа, кончается ошибкой вызова, а не записью.
//!
//! Сравните с `fsck` и `sysupdate`: те живут в оболочке именно потому, что
//! работают с томом мимо файловой системы, и вынести их наружу означало бы
//! отдать программе блочное устройство.
//!
//! # Куда ставятся пакеты
//!
//! В `/opt/<имя>`, а не в `/bin` и не в `/usr`. Корень системы с фазы 32
//! смонтирован только на чтение и заменяется обновлением целиком — пакет,
//! положенный внутрь него, исчез бы при первом же обновлении, причём молча.
//! `/opt` живёт на разделе состояния, который обновление не трогает.
//!
//! Реестр — там же: `/var/lib/pkg/<имя>.pkg`, и в нём лежит **манифест как
//! есть**. Не выжимка из него: удалять и проверять нужно ровно то, что было
//! положено, и своя запись о том же самом разошлась бы с манифестом ровно в
//! той мере, в какой её потом правили бы порознь.
//!
//! # Пакет по имени и зависимости
//!
//! `pkg install chromium` — без пути: пакет ищется на носителе `/media` (по
//! имени из манифеста или по началу имени файла), и недостающие зависимости
//! (`requires=`) ставятся оттуда же первыми (фаза 71i: Chromium тянет корень
//! Debian). Путь к файлу по-прежнему годится. Репозитория в сети нет — только
//! то, что лежит на носителе.
//!
//! С 13.12 <носитель> - не только `/media` установленной системы, но и сам
//! носитель Live: `FREEOS/PKG` дерева ISO на флешке или Ventoy (`/iso-usb*`),
//! ISO в приводе (`/iso*`), флешки (`/usb*`) - `user_progs::medium`. Один
//! пакет в нескольких местах берётся один раз: новее версия, при равной - первое
//! место.

#![no_std]
#![no_main]

extern crate alloc;

use fpk::{Header, Kind, Manifest, Rights};
use osupdate::keys::Trusted;
use user_progs::{
    Args, Dirent, Line, Path, close, create, exit, file_size, mkdir, open, println,
    read, read_at, readdir, remove, rename, spawn, stat, wait, write,
};
use user_abi::Stat;

/// Куда раскладывается содержимое пакетов.
const OPT: &str = "/opt";

/// Где лежит реестр установленного.
const REGISTRY: &str = "/var/lib/pkg";

/// Буфер под манифест.
///
/// Статический, а не на стеке: стека у программы восемь страниц, и тридцать два
/// килобайта на нём — это треть всего, что у неё есть, отданная под то, что
/// живёт от начала работы до конца.
static mut MANIFEST: [u8; fpk::MAX_MANIFEST] = [0; fpk::MAX_MANIFEST];

/// Доверенные ключи (`/os-keys`) — для пакетов, просящих право `devices`.
static mut KEYFILE: [u8; 4096] = [0; 4096];

/// Буфер, которым переливается содержимое файлов.
///
/// 128 КиБ, а не страница (фаза 71h): пакет Chromium — 230 МБ, и по 4 КиБ это
/// шестьдесят тысяч записей, каждая со своим обновлением метаданных ext2, —
/// четверть часа. Память программы с фазы 70e предела на задачу не имеет.
static mut CHUNK: [u8; 128 * 1024] = [0; 128 * 1024];

/// Запись реестра прежней версии при обновлении (14.12): её файлы, которых
/// нет в новой, снимаются.
static mut OLD_MANIFEST: [u8; fpk::MAX_MANIFEST] = [0; fpk::MAX_MANIFEST];

/// `pkg install --downgrade` (14.12): старшую версию разрешено заменить
/// младшей.
static mut DOWNGRADE: bool = false;

/// Что сказать уведомлением об обновлении (`--notify`, 14.12).
static mut UPDATED: Option<alloc::string::String> = None;

/// `pkg install --force`, `pkg remove --force` (23.12): менять файлы и под
/// работающей программой. Она доживает на прежних файлах (`fs::orphan`), но
/// всё, что откроет потом, будет уже новым.
static mut FORCE: bool = false;

/// Кто ставит: человек, само обновление (`--auto`: занятое откладывается) или
/// `pkg settle` - то, что было отложено.
#[derive(Clone, Copy, PartialEq, Eq)]
enum By {
    Person,
    Update,
    /// `--later` - отложить, даже если свободен: ждёт нужный ему пакет.
    Later,
    Settle,
}

static mut BY: By = By::Person;

fn by() -> By {
    // SAFETY: the program is single-threaded.
    unsafe { BY }
}

fn forced() -> bool {
    // SAFETY: the program is single-threaded.
    unsafe { FORCE }
}

/// Код: из пакета работает программа, ничего не сделано.
const IN_USE: i64 = 5;
/// Код: обновление отложено до закрытия программы.
const DEFERRED: i64 = 6;

/// Скачанные обновления, которые ждут закрытия программы: `<имя>.fpk` и
/// `<имя>.manifest` рядом.
const PENDING: &str = "/var/lib/pkg/pending";

/// Сколько ждать закрывающуюся программу, прежде чем отказать человеку.
const GRACE_MS: u64 = 3_000;

/// Суффикс нового файла, пока прежний на месте (обновление, 14.12).
const STAGED: &str = ".pkgnew";

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: значения пришли от ядра в том виде, в каком их описывает договор.
    let args = unsafe { Args::new(argc, argv) };

    let code = match args.get(1) {
        // `--notify` (14.12): a double click on an `.fpk` in «Файлы» or on
        // the desktop - nobody looks at the terminal, the outcome comes as a
        // notification. `--downgrade` (14.12): an older version may replace
        // the installed one.
        Some("install") => {
            let mut notify = false;
            let mut path = None;
            let mut index = 2;
            while let Some(arg) = args.get(index) {
                match arg {
                    "--notify" => notify = true,
                    // SAFETY: the program is single-threaded.
                    "--downgrade" => unsafe { DOWNGRADE = true },
                    // SAFETY: the same.
                    "--force" => unsafe { FORCE = true },
                    // SAFETY: the same.
                    "--auto" => unsafe { BY = By::Update },
                    // SAFETY: the same.
                    "--later" => unsafe { BY = By::Later },
                    _ if path.is_none() => path = Some(arg),
                    _ => {}
                }
                index += 1;
            }
            match path {
                Some(path) => {
                    let code = install(path);
                    if notify {
                        tell(path, code);
                    }
                    code
                }
                None => usage(),
            }
        }
        Some("list") => list(),
        Some("verify") => verify(args.get(2)),
        Some("remove") => {
            let mut notify = false;
            let mut name = None;
            let mut index = 2;
            while let Some(arg) = args.get(index) {
                match arg {
                    "--notify" => notify = true,
                    // SAFETY: the program is single-threaded.
                    "--force" => unsafe { FORCE = true },
                    _ if name.is_none() => name = Some(arg),
                    _ => {}
                }
                index += 1;
            }
            match name {
                Some(name) => {
                    let code = remove_package(name);
                    if notify && code == IN_USE {
                        tell_in_use(name, "Программа не удалена");
                    }
                    code
                }
                None => usage(),
            }
        }
        // 23.12: the kernel runs it at boot and when a program closes.
        Some("settle") => settle(),
        _ => usage(),
    };

    // Install and remove change /opt and the registry: bring them to the
    // disk before saying we are done (27.11, ROADMAP: a plug pulled right
    // after `pkg remove`/`install` left the registry out of step with /opt -
    // native programs had no `sync`).
    if matches!(args.get(1), Some("install" | "remove" | "settle")) {
        if user_progs::sync() {
            println("  pkg: synced to disk");
        } else {
            println("  pkg: sync to disk failed");
        }
    }

    exit(code)
}

/// The outcome of `pkg install --notify FILE` as a notification (14.12): a
/// system update container is not a package - its command is named.
fn tell(path: &str, code: i64) {
    let file = path.rsplit('/').next().unwrap_or(path);
    let system = {
        let fd = open(path);
        let kind = if fd >= 0 { read_header(fd).ok().map(|header| header.kind) } else { None };
        if fd >= 0 {
            close(fd);
        }
        kind.is_some_and(|kind| kind != Kind::Package)
    };
    if code == 0 {
        // Об обновлении (14.12) стол не знает: имя пакета ему уже знакомо, -
        // говорит `pkg`: «… обновлён до X».
        // SAFETY: the program is single-threaded.
        if let Some(body) = unsafe { (*core::ptr::addr_of_mut!(UPDATED)).take() } {
            let shown = user_progs::notify_post_as("Установка пакета", "Пакет обновлён", &body).is_some();
            Line::new().str("pkg: told '").str(&body).str("'").str(if shown { "" } else { " (no notification)" }).end();
            return;
        }
        // Об установленной программе стол говорит сам («… установлен»,
        // «Открыть»): вторая карточка была бы лишней.
        Line::new().str("pkg: installed from ").str(file).str(" (the desktop tells)").end();
        return;
    }
    if code == IN_USE {
        // SAFETY: см. `MANIFEST`.
        let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
        let name = user_progs::medium::with_manifest(path, buffer, |manifest| manifest.name().ok().map(alloc::string::String::from));
        tell_in_use(name.as_deref().unwrap_or(file), "Программа не обновлена");
        return;
    }
    let (title, body) = if system {
        ("Это обновление системы", alloc::format!("«{file}» — обновление FossAi, а не пакет программы. Установить: sysupdate apply {path}"))
    } else {
        ("Пакет не установлен", alloc::format!("«{file}»: установка не удалась (код {code}). Подробности — в терминале: pkg install {path}"))
    };
    let shown = user_progs::notify_post_as("Установка пакета", title, &body).is_some();
    Line::new().str("pkg: told '").str(title).str("' for ").str(file).str(if shown { "" } else { " (no notification)" }).end();
}

fn usage() -> i64 {
    println("  usage: pkg install [--notify] [--downgrade] [--force] <name | file.fpk>");
    println("         pkg list");
    println("         pkg verify [name]");
    println("         pkg remove [--notify] [--force] <name>");
    println("  --force: even while a program of the package runs");
    1
}

// Коды: 0 - готово, 1 - отказ, 5 - из пакета работает программа, 6 - обновление
// отложено до её закрытия (`--auto`, `--later`: сама система).

// --- установка --------------------------------------------------------------

/// Сколько уровней зависимостей разбирать — от петли в манифестах.
const MAX_DEPTH: u32 = 4;

/// Поставить пакет: файл по пути или пакет по имени с носителя.
///
/// Как `apt install`: пакет, названный по имени или путём к файлу на носителе
/// (13.12), тянет недостающие зависимости с носителя; зависимости, которой на
/// носителе нет, - отказ («... is not installed: it requires X, which could
/// not be installed»). Как `dpkg -i`: файл вне носителя (`/tmp/x.fpk`)
/// ставится сам по себе и без зависимостей отказывает («requires X, which is
/// not installed»).
fn install(argument: &str) -> i64 {
    install_with_requirements(argument, 0)
}

fn install_with_requirements(argument: &str, depth: u32) -> i64 {
    let mut found = Path::new();
    let path = if argument.contains('/') {
        argument
    } else {
        if !find_on_media(argument, &mut found) {
            Line::new()
                .str("pkg: no package '")
                .str(argument)
                .str("' on the medium (")
                .str(user_progs::medium::WHERE)
                .str(")")
                .end();
            return 1;
        }
        found.as_str()
    };
    // A package on the medium named by its path (`drvd` installs
    // `/media/ldhost-net-1.0.fpk` or, in the Live system,
    // `/iso-usb/FREEOS/PKG/LDHOSTNT.FPK`, 13.12) gets its requirements from
    // the medium too, as one named by its name.
    if depth < MAX_DEPTH && (!argument.contains('/') || user_progs::medium::on_medium(argument)) {
        let mut names = [[0u8; 64]; 8];
        let mut lengths = [0usize; 8];
        let count = requirements(path, &mut names, &mut lengths);
        for index in 0..count {
            let Ok(required) = core::str::from_utf8(&names[index][..lengths[index]]) else {
                continue;
            };
            if is_installed(required) {
                continue;
            }
            Line::new().str("pkg: ").str(required).str(" is needed first; installing it").end();
            let code = install_with_requirements(required, depth + 1);
            if code != 0 {
                Line::new()
                    .str("pkg: ")
                    .str(argument)
                    .str(" is not installed: it requires ")
                    .str(required)
                    .str(", which could not be installed")
                    .end();
                return code;
            }
        }
    }
    install_file(path)
}

/// Имена зависимостей пакета в файле `path` (не больше восьми).
fn requirements(path: &str, names: &mut [[u8; 64]; 8], lengths: &mut [usize; 8]) -> usize {
    let fd = open(path);
    if fd < 0 {
        return 0;
    }
    let mut count = 0;
    if let Ok(header) = read_header(fd) {
        // SAFETY: программа однопоточна; буфер манифеста занят только до
        // конца этой функции.
        let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
        if let Ok(manifest) = read_manifest(fd, &header, buffer) {
            for required in manifest.requires().take(8) {
                if required.len() <= 64 {
                    names[count][..required.len()].copy_from_slice(required.as_bytes());
                    lengths[count] = required.len();
                    count += 1;
                }
            }
        }
    }
    close(fd);
    count
}

/// Найти на носителе пакет по имени: имя из манифеста или начало имени
/// файла до версии (`linuxweb` у `linuxweb-150.fpk`). Носитель - все места
/// `user_progs::medium::PLACES` (13.12: и дерево ISO живой системы); из
/// одинаковых - новее версия.
fn find_on_media(name: &str, out: &mut Path) -> bool {
    // SAFETY: см. [`requirements`].
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
    let Some(package) = user_progs::medium::find(name, buffer) else {
        return false;
    };
    match Path::from(&package.path) {
        Some(path) => {
            *out = path;
            true
        }
        None => false,
    }
}

/// Поставить пакет из файла.
///
/// Порядок шагов выбран так, чтобы отказ на любом из них не оставлял системе
/// половину пакета **без записи о нём**: реестр пишется последним, но каталог
/// пакета создаётся первым и под своим именем, поэтому неудавшаяся установка
/// видна как каталог в `/opt`, о котором `pkg list` молчит. Это хуже, чем
/// транзакция, и лучше, чем тишина; настоящая транзакция потребовала бы
/// переименования каталога целиком, а `rename` на непустом каталоге эта ФС не
/// умеет.
fn install_file(path: &str) -> i64 {
    let fd = open(path);
    if fd < 0 {
        Line::new()
            .str("pkg: cannot open ")
            .str(path)
            .end();
        return 1;
    }

    let header = match read_header(fd) {
        Ok(header) => header,
        Err(code) => {
            close(fd);
            return code;
        }
    };
    if header.kind != Kind::Package {
        println("pkg: this container holds a system image, not a package; use sysupdate");
        close(fd);
        return 1;
    }

    // SAFETY: программа однопоточна, и второго обращения к буферу за время
    // работы этой функции не существует.
    let manifest_bytes = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
    let manifest = match read_manifest(fd, &header, manifest_bytes) {
        Ok(manifest) => manifest,
        Err(code) => {
            close(fd);
            return code;
        }
    };

    let (Ok(name), Ok(version)) = (manifest.name(), manifest.version()) else {
        println("pkg: the manifest lacks a usable name or version");
        close(fd);
        return 1;
    };

    // Права — до первой записи и до зависимостей: манифест, просящий
    // непонятное, отвергается целиком. Молча пропустить незнакомое имя значило
    // бы поставить пакет, который не заработает, а разбираться пришлось бы по
    // его поведению. Что означает каждое право и что из этого проверяется
    // сегодня — в `fpk::Rights`.
    let rights = match manifest.rights() {
        Ok(rights) => rights,
        Err(err) => {
            Line::new()
                .str("pkg: ")
                .str(err.text())
                .end();
            close(fd);
            return 1;
        }
    };

    // Право на устройство — только подписанному пакету (веха «драйверы», Д2).
    // Без IOMMU драйвер с DMA пишет в любую память машины, то есть такой пакет
    // равен ядру по силе, и верить ему можно ровно настолько, насколько
    // верят тому, кто подписал систему: ключи те же, `/os-keys`.
    // 21.12: a package `ddk-*` made by `ddk run` on this machine is signed by
    // the developer key the person allowed (`ddk devmode on`, `/etc/ddk.cfg`).
    let developer = signed_by_developer(fd, &header, manifest.text().as_bytes(), name);
    if rights.contains(Rights::DEVICES) && !developer && !signed_by_trusted(fd, &header, manifest.text().as_bytes()) {
        Line::new()
            .str("pkg: ")
            .str(name)
            .str(" asks for the right to devices and is not signed by a key this system trusts; refusing")
            .end();
        close(fd);
        return 1;
    }
    // Подписанный пакет (браузер OBSOS, драйверы) обязан сходиться с ключом
    // системы: подпись есть, а не сходится — пакет подменён по дороге или
    // подписан чужим, ставить нельзя. Неподписанный ставится, но вслух.
    if developer {
        Line::new()
            .str("pkg: ")
            .str(name)
            .str(" is signed by the driver developer key of this machine (driver developer mode, /etc/ddk.cfg)")
            .end();
    } else if header.is_signed() {
        if !signed_by_trusted(fd, &header, manifest.text().as_bytes()) {
            Line::new()
                .str("pkg: ")
                .str(name)
                .str(" is signed, but not by a key this system trusts (or was changed after signing); refusing")
                .end();
            close(fd);
            return 1;
        }
        Line::new().str("pkg: ").str(name).str(" signature ok").end();
    } else {
        Line::new().str("pkg: ").str(name).str(" is not signed").end();
    }
    // Память «на запись и исполнение» (JIT) пока ставится без вопроса, но
    // вслух: окно «программа просит JIT — разрешить?» для пакетов без
    // доверенной подписи записано в ROADMAP («Разрешение JIT»).
    if rights.contains(Rights::JIT) {
        Line::new()
            .str("pkg: ")
            .str(name)
            .str(" asks for jit: its Linux programs may write and run their own machine code")
            .end();
    }
    for drive in manifest.drives() {
        match drive {
            Some(drive) => {
                let mut line = Line::new();
                line.str("pkg: ").str(name).str(" drives ").hex4(drive.vendor).str(":").hex4(drive.device);
                // 21.12: only the card with this subsystem.
                if let Some((vendor, device)) = drive.subsystem {
                    line.str("/").hex4(vendor).str(":").hex4(device);
                }
                line.end();
            }
            None => {
                Line::new()
                    .str("pkg: ")
                    .str(name)
                    .str(" names a device it drives in a form other than vendor:device[/subvendor:subdevice]")
                    .end();
                close(fd);
                return 1;
            }
        }
    }

    // Зависимости проверяются до первой записи: пакет, поставленный наполовину
    // и снесённый обратно, — это две операции там, где достаточно ни одной.
    for required in manifest.requires() {
        if !is_installed(required) {
            Line::new()
                .str("pkg: ")
                .str(name)
                .str(" requires ")
                .str(required)
                .str(", which is not installed")
                .end();
            close(fd);
            return 1;
        }
    }

    let mut root = Path::new();
    if !root.push(OPT) || !root.join(name) {
        println("pkg: the package name makes the install path too long");
        close(fd);
        return 1;
    }
    // Уже стоящий пакет - обновление (14.12, Роман: повторная установка
    // отказывала «already installed»). Новые файлы кладутся рядом
    // (`<файл>.pkgnew`) и заменяют прежние, только когда записаны все;
    // файлы прежней версии, которых нет в новой, снимаются по её записи
    // реестра; запись реестра меняется последней. Младшая версия поверх
    // старшей - только с `--downgrade`.
    let previous = if is_installed(name) { Some(version_of(name)) } else { None };
    if let Some(old) = &previous {
        // SAFETY: the program is single-threaded.
        let downgrade = unsafe { DOWNGRADE };
        if compare_versions(version, old.as_str()) == core::cmp::Ordering::Less && !downgrade {
            Line::new()
                .str("pkg: ")
                .str(name)
                .str(" ")
                .str(old.as_str())
                .str(" is installed and ")
                .str(version)
                .str(" is older; refusing (pkg install --downgrade <file> to go back)")
                .end();
            close(fd);
            return 1;
        }
    }
    let updating = previous.is_some();
    // Два `pkg` над одним пакетом (служба обновлений и человек) - по очереди.
    if !operation(name) {
        close(fd);
        return 1;
    }
    // 23.12: пакет, из которого работают, не трогается (WordCraft погиб с
    // несохранённым документом, когда его заменило само обновление).
    if updating && !forced() {
        if by() == By::Later || (by() != By::Settle && in_use(name)) || (by() == By::Settle && busy_now(name)) {
            close(fd);
            return occupied(path, name, version, &manifest);
        }
    }

    if !ensure_tree(OPT) || !ensure_tree(REGISTRY) {
        println("pkg: cannot create /opt or the registry directory");
        close(fd);
        return 1;
    }
    // Каталог от прежней установки может остаться: удаление снимает только
    // файлы пакета, а то, что программы пакета написали у себя сами (профиль,
    // кэш), остаётся — и пакет не зарегистрирован. Такой каталог годится
    // (фаза 71i: после программ Linux корень `/opt/debian` не пустел).
    if mkdir(root.as_str(), 0o755) < 0 && !exists(root.as_str()) {
        Line::new()
            .str("pkg: cannot create ")
            .str(root.as_str())
            .end();
        close(fd);
        return 1;
    }

    let base = root.len();
    let mut files = 0u64;
    let mut bytes = 0u64;
    let mut leftovers = 0u64;
    if updating {
        Line::new().str("pkg: copying the new files of ").str(name).str(" next to the old ones").end();
    }

    for entry in manifest.files() {
        let Ok(entry) = entry else {
            println("pkg: the manifest has a file line that does not parse");
            close(fd);
            return 1;
        };

        root.truncate(base);
        if !root.join(entry.path) || (updating && !root.push(STAGED)) {
            println("pkg: a path inside the package is too long");
            if updating {
                drop_staged(&manifest, base);
            }
            close(fd);
            return 1;
        }
        // Каталоги внутри пакета создаются правами `0755` и от имени того, кто
        // ставит: их права — свойство системы, а не архива. См. заголовок
        // крейта `fpk`.
        if !ensure_parents(root.as_str(), base) {
            Line::new()
                .str("pkg: cannot create the directory for ")
                .str(entry.path)
                .end();
            if updating {
                drop_staged(&manifest, base);
            }
            close(fd);
            return 1;
        }
        if updating {
            // Остаток прерванного обновления.
            remove(root.as_str());
        }

        let mut written = copy_out(fd, header.payload_offset() + entry.offset, entry.size, root.as_str(), entry.mode);
        // 18.12 (CI 50159771223): a file on a path of the package under
        // /opt/<name> while the package is not installed belongs to no
        // package - a remove that did not reach the disk left it. Taking it
        // for someone else's file blocked every later install (`ERR_EXISTS`,
        // "error -14"). Only a plain file is replaced, never a directory.
        if written == user_abi::ERR_EXISTS && !updating && is_plain_file(root.as_str()) && remove(root.as_str()) >= 0 {
            leftovers += 1;
            written = copy_out(fd, header.payload_offset() + entry.offset, entry.size, root.as_str(), entry.mode);
        }
        if written < 0 {
            Line::new()
                .str("pkg: cannot write ")
                .str(root.as_str())
                .str(" (error ")
                .signed(written)
                .str(")")
                .end();
            if updating {
                drop_staged(&manifest, base);
                Line::new().str("pkg: ").str(name).str(" stays at its previous version").end();
            }
            close(fd);
            return 1;
        }
        files += 1;
        bytes += entry.size;
    }

    close(fd);

    if leftovers > 0 {
        Line::new()
            .str("pkg: ")
            .str(name)
            .str(": ")
            .num(leftovers)
            .str(" leftover file(s) of no package replaced")
            .end();
    }

    let sign = if developer { "developer" } else if header.is_signed() { "trusted" } else { "unsigned" };
    if let Some(old) = &previous {
        // Отсюда и до конца перестановки программы пакета не стартуют, а
        // ждут; запущенная, пока копировались файлы, - причина не начинать.
        match user_progs::package_claim(name, forced()) {
            0 => {}
            user_abi::ERR_EXISTS => {
                drop_staged(&manifest, base);
                return occupied(path, name, version, &manifest);
            }
            code => Line::new().str("pkg: cannot reserve ").str(name).str(" (").signed(code).str("); replacing it anyway").end(),
        }
        // Выключение посреди перестановки (23.12): новые файлы целиком на
        // диске, и запись `<имя>.commit` говорит `pkg settle` следующей
        // загрузки довести начатое.
        if !user_progs::sync() || !write_journal(name, sign, manifest.text()) || !user_progs::sync() {
            println("pkg: cannot write the journal of the update; nothing was changed");
            remove(&journal_of(name));
            drop_staged(&manifest, base);
            Line::new().str("pkg: ").str(name).str(" stays at its previous version").end();
            return 1;
        }
        Line::new().str("pkg: replacing the files of ").str(name).end();
        if !replace_files(name, &manifest, base) {
            return 1;
        }
        let caption = manifest.field("caption").filter(|caption| !caption.is_empty()).unwrap_or(name);
        let body = if old.as_str() == version {
            alloc::format!("«{caption}» {version} переустановлен")
        } else {
            alloc::format!("«{caption}» обновлён до {version} (был {})", old.as_str())
        };
        // SAFETY: the program is single-threaded.
        unsafe { *core::ptr::addr_of_mut!(UPDATED) = Some(body) };
    }

    // Реестр — последним: запись о пакете утверждает, что всё предыдущее
    // состоялось.
    if !write_registry(name, manifest.text()) {
        println("pkg: the files are in place but the registry entry could not be written");
        return 1;
    }
    // 21.12: how the package was signed - «Программы и компоненты» show it.
    write_signature(name, sign);
    if updating {
        end_journal(name);
        user_progs::package_release(name);
    }
    if by() == By::Settle || !pending_newer(name, version) {
        drop_pending(name);
    }

    match &previous {
        Some(old) => Line::new()
            .str("pkg: updated ")
            .str(name)
            .str(" ")
            .str(old.as_str())
            .str(" -> ")
            .str(version)
            .str(", ")
            .num(files)
            .str(" file(s), ")
            .num(bytes)
            .str(" bytes in ")
            .str(root_of(name).as_str())
            .end(),
        None => Line::new()
            .str("pkg: installed ")
            .str(name)
            .str(" ")
            .str(version)
            .str(", ")
            .num(files)
            .str(" file(s), ")
            .num(bytes)
            .str(" bytes in ")
            .str(root_of(name).as_str())
            .end(),
    }

    // Права называются вслух при установке, и это не отчётность. Человек
    // ставит программу один раз, а решает по этой строке — «калькулятору нужна
    // сеть» видно здесь и больше нигде.
    let mut names = [0u8; 32];
    Line::new()
        .str("pkg: ")
        .str(name)
        .str(" may use ")
        .str(rights.write_names(&mut names))
        .end();
    setup(name, manifest.field("setup"));
    0
}

/// `setup=` of the manifest (24.11.2026, VLC): a command run once after the
/// files are in place, by whoever installs (the one who may write the
/// package directory), and waited for - a cache the program cannot write
/// itself later (VLC's `plugins.dat`: its plugins directory is read-only
/// for the person who plays a video). Its failure does not undo the
/// install: the program works without the cache, only slower.
fn setup(name: &str, command: Option<&str>) {
    let Some(command) = command.filter(|command| !command.is_empty()) else {
        return;
    };
    Line::new().str("pkg: ").str(name).str(" setup: ").str(command).end();
    let code = wait(spawn(command));
    Line::new().str("pkg: ").str(name).str(" setup done, code ").signed(code).end();
}

// --- перечисление -----------------------------------------------------------

fn list() -> i64 {
    let fd = open(REGISTRY);
    if fd < 0 {
        println("pkg: no packages are installed");
        return 0;
    }

    let mut entry = Dirent::default();
    let mut count = 0u64;
    while readdir(fd, &mut entry) {
        let Some(file) = entry.name() else { continue };
        let Some(name) = file.strip_suffix(".pkg") else { continue };
        // Версия читается из самой записи реестра: держать её ещё и в имени
        // файла значило бы иметь два источника одного факта.
        Line::new()
            .str("  ")
            .str(name)
            .str("  ")
            .str(version_of(name).as_str())
            .end();
        count += 1;
    }
    close(fd);

    Line::new()
        .str("pkg: ")
        .num(count)
        .str(" package(s) installed")
        .end();
    0
}

// --- проверка ---------------------------------------------------------------

/// Сверить установленное с тем, что записано в реестре.
///
/// Без имени — все пакеты; с именем — один. Проверяется размер и контрольная
/// сумма каждого файла: размер отвечает на вопрос «файл тот», сумма — «файл не
/// менялся». Права намеренно не проверяются: их вправе поменять администратор
/// машины, и объявлять это порчей пакета было бы неверно.
fn verify(only: Option<&str>) -> i64 {
    if let Some(name) = only {
        return verify_one(name);
    }

    let fd = open(REGISTRY);
    if fd < 0 {
        println("pkg: no packages are installed");
        return 0;
    }
    // Имена собираются по одному и проверяются сразу: списка в памяти у
    // программы без кучи всё равно не построить, а каталог реестра при проверке
    // не меняется.
    let mut entry = Dirent::default();
    let mut worst = 0i64;
    let mut checked = 0u64;
    while readdir(fd, &mut entry) {
        let Some(file) = entry.name() else { continue };
        let Some(name) = file.strip_suffix(".pkg") else { continue };
        let mut owned = [0u8; 64];
        let Some(name) = keep(name, &mut owned) else { continue };
        if verify_one(name) != 0 {
            worst = 1;
        }
        checked += 1;
    }
    close(fd);

    Line::new()
        .str("pkg: verified ")
        .num(checked)
        .str(" package(s)")
        .end();
    worst
}

fn verify_one(name: &str) -> i64 {
    if !operation(name) {
        return 1;
    }
    // SAFETY: программа однопоточна; буфер не используется ничем другим, пока
    // исполняется эта функция.
    let manifest_bytes = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
    let Some(manifest) = read_registry(name, manifest_bytes) else {
        Line::new()
            .str("pkg: ")
            .str(name)
            .str(" is not installed")
            .end();
        return 1;
    };

    let mut root = root_of(name);
    let base = root.len();
    let mut bad = 0u64;
    let mut good = 0u64;

    for entry in manifest.files() {
        let Ok(entry) = entry else {
            println("pkg: the registry entry has a line that does not parse");
            return 1;
        };
        root.truncate(base);
        if !root.join(entry.path) {
            bad += 1;
            continue;
        }

        match check_file(root.as_str(), entry.size, entry.crc) {
            Ok(()) => good += 1,
            Err(why) => {
                Line::new()
                    .str("  ")
                    .str(root.as_str())
                    .str(": ")
                    .str(why)
                    .end();
                bad += 1;
            }
        }
    }

    Line::new()
        .str("pkg: ")
        .str(name)
        .str(": ")
        .num(good)
        .str(" file(s) intact, ")
        .num(bad)
        .str(" changed or missing")
        .end();
    i64::from(bad != 0)
}

/// Прочитать файл целиком и сверить длину с суммой.
fn check_file(path: &str, size: u64, crc: u32) -> Result<(), &'static str> {
    let fd = open(path);
    if fd < 0 {
        return Err("missing");
    }
    let actual = file_size(fd);
    if actual < 0 || actual as u64 != size {
        close(fd);
        return Err("size differs");
    }

    // SAFETY: программа однопоточна; буфер переливания в это время свободен.
    let chunk = unsafe { &mut *core::ptr::addr_of_mut!(CHUNK) };
    let mut sum = fpk::CRC32_INIT;
    loop {
        let read_bytes = read(fd, chunk);
        if read_bytes < 0 {
            close(fd);
            return Err("unreadable");
        }
        if read_bytes == 0 {
            break;
        }
        sum = fpk::crc32_update(sum, &chunk[..read_bytes as usize]);
    }
    close(fd);

    if sum == crc { Ok(()) } else { Err("contents changed") }
}

// --- удаление ---------------------------------------------------------------

/// Снести пакет: ровно те файлы, что в нём были, и ни одного чужого.
///
/// Каталоги удаляются только пустыми и только те, что были созданы под пакет.
/// Порядок обратный установке — от самых глубоких, — и делается это повторными
/// проходами, а не сортировкой: списка каталогов без кучи не построить, а
/// проходов по манифесту в пакете из десятка файлов всё равно два-три.
fn remove_package(name: &str) -> i64 {
    // SAFETY: программа однопоточна.
    let manifest_bytes = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
    let Some(manifest) = read_registry(name, manifest_bytes) else {
        Line::new()
            .str("pkg: ")
            .str(name)
            .str(" is not installed")
            .end();
        return 1;
    };

    if !operation(name) {
        return 1;
    }
    let settling = by() == By::Settle;
    if !settling && !forced() && in_use(name) {
        return IN_USE;
    }
    if !settling && user_progs::package_claim(name, forced()) == user_abi::ERR_EXISTS {
        say_in_use(name);
        return IN_USE;
    }
    // Скачанное обновление удаляемой программы не вернёт её обратно.
    drop_pending(name);
    // Оборванное удаление `pkg settle` доведёт до конца (23.12).
    let mark = alloc::format!("{REGISTRY}/{name}.removing");
    let fd = user_progs::open_write(&mark, true, true);
    if fd >= 0 {
        close(fd);
        user_progs::sync();
    }
    Line::new().str("pkg: removing the files of ").str(name).end();

    let mut root = root_of(name);
    let base = root.len();
    let mut removed = 0u64;
    let mut failed = 0u64;

    for entry in manifest.files() {
        let Ok(entry) = entry else { continue };
        root.truncate(base);
        if !root.join(entry.path) {
            failed += 1;
            continue;
        }
        // Отсутствующий файл — не отказ: его мог снести человек, и жаловаться
        // на то, что работа уже сделана, незачем.
        if remove(root.as_str()) < 0 && exists(root.as_str()) {
            Line::new()
                .str("  cannot remove ")
                .str(root.as_str())
                .end();
            failed += 1;
        } else {
            removed += 1;
        }
    }

    remove_empty_dirs(&manifest, &mut root, base);
    // И сам каталог пакета — последним.
    root.truncate(base);
    remove(root.as_str());

    // Файл остался — запись реестра остаётся тоже. Стёртая, она сделала бы
    // пакет «не установленным», а поставить его заново не дал бы оставшийся
    // каталог: машина застряла бы между двумя состояниями. Так случалось с
    // драйвером, который поставил `drvd` от root, а снять пытался человек.
    if failed != 0 {
        Line::new()
            .str("pkg: ")
            .str(name)
            .str(" stays installed: ")
            .num(failed)
            .str(" file(s) could not be removed")
            .end();
        remove(&mark);
        return 1;
    }

    let mut registry = registry_of(name);
    if remove(registry.as_str()) < 0 {
        println("pkg: the files are gone but the registry entry stayed");
        failed += 1;
    } else {
        // 21.12: «Программы и компоненты» look for what the removed
        // package left (its settings, cache, keys) by this list.
        remove(&alloc::format!("{REGISTRY}/{name}.sig"));
        note_removed(name, manifest.version().unwrap_or(""));
        user_progs::sync();
        remove(&mark);
    }
    user_progs::package_release(name);
    registry.truncate(0);

    Line::new()
        .str("pkg: removed ")
        .str(name)
        .str(", ")
        .num(removed)
        .str(" file(s), ")
        .num(failed)
        .str(" failure(s)")
        .end();
    i64::from(failed != 0)
}

/// Пустые каталоги пакета, изнутри наружу. Проходы повторяются, пока хоть
/// что-нибудь удаляется: каталог становится пустым только после того, как
/// опустеют все его подкаталоги.
fn remove_empty_dirs(manifest: &Manifest<'_>, root: &mut Path, base: usize) {
    let mut progress = true;
    while progress {
        progress = false;
        for entry in manifest.files() {
            let Ok(entry) = entry else { continue };
            let mut at = 0usize;
            // Каждый префикс пути внутри пакета — кандидат в пустые каталоги.
            while let Some(cut) = entry.path[at..].find('/') {
                at += cut;
                root.truncate(base);
                if root.join(&entry.path[..at]) && remove(root.as_str()) >= 0 {
                    progress = true;
                }
                at += 1;
            }
        }
    }
    root.truncate(base);
}

// --- обновление (14.12) -----------------------------------------------------

/// Снять уже записанные `<файл>.pkgnew` неудавшегося обновления: прежняя
/// версия остаётся как была.
fn drop_staged(manifest: &Manifest<'_>, base: usize) {
    let mut root = Path::new();
    root.push(OPT);
    let Some(name) = manifest.name().ok() else { return };
    root.join(name);
    for entry in manifest.files() {
        let Ok(entry) = entry else { continue };
        root.truncate(base);
        if root.join(entry.path) && root.push(STAGED) {
            remove(root.as_str());
        }
    }
}

/// Поставить новые файлы на место прежних и снять файлы прежней версии,
/// которых в новой нет. `false` - не всё встало (сказано строкой).
fn replace_files(name: &str, manifest: &Manifest<'_>, base: usize) -> bool {
    let mut root = root_of(name);
    let mut staged = root_of(name);
    let mut failed = 0u64;
    for entry in manifest.files() {
        let Ok(entry) = entry else { continue };
        root.truncate(base);
        staged.truncate(base);
        if !root.join(entry.path) || !staged.join(entry.path) || !staged.push(STAGED) {
            failed += 1;
            continue;
        }
        // Нового файла рядом уже нет - он встал до того, как машину
        // выключили (`pkg settle` повторяет перестановку с начала).
        let mut info = Stat::default();
        if !exists(staged.as_str()) && stat(root.as_str(), &mut info) == 0 && info.size == entry.size {
            continue;
        }
        remove(root.as_str());
        if rename(staged.as_str(), root.as_str()) < 0 {
            Line::new().str("pkg: cannot put ").str(root.as_str()).str(" in place").end();
            failed += 1;
        }
    }
    // Прежняя запись реестра: её файлы, которых нет в новом манифесте.
    // SAFETY: the program is single-threaded; the buffer is free here.
    let old_bytes = unsafe { &mut *core::ptr::addr_of_mut!(OLD_MANIFEST) };
    let mut dropped = 0u64;
    if let Some(old) = read_registry(name, old_bytes) {
        for entry in old.files() {
            let Ok(entry) = entry else { continue };
            let kept = manifest.files().any(|new| new.is_ok_and(|new| new.path == entry.path));
            root.truncate(base);
            if !kept && root.join(entry.path) && remove(root.as_str()) >= 0 {
                dropped += 1;
            }
        }
        remove_empty_dirs(&old, &mut root, base);
    }
    if dropped > 0 {
        Line::new().str("pkg: ").str(name).str(": ").num(dropped).str(" file(s) of the previous version removed").end();
    }
    if failed != 0 {
        Line::new().str("pkg: ").str(name).str(": ").num(failed).str(" file(s) could not be replaced; the registry keeps the previous version").end();
        return false;
    }
    true
}

// --- занятый пакет, отложенное и оборванное (23.12) --------------------------
//
// Правила - в `crates/kernel/src/user/pkguse.rs`: кто работает из пакета и чьи
// файлы сейчас меняют, знает ядро.

/// Одна работа над пакетом за раз. Имя с `~` пакетом не бывает, и программ
/// оно не держит; отдаётся с концом программы.
///
/// Замену, оборванную выключением, доводит `pkg settle` загрузки: до него
/// файлы двух версий вперемешку, и остальные (`verify`, `install`, `remove`)
/// ждут. Не довёл за минуту - значит, и не доведёт: тогда `pkg install` и
/// есть способ починить пакет.
fn operation(name: &str) -> bool {
    let lock = alloc::format!("~{name}");
    let started = user_progs::uptime_ms();
    let mut said = false;
    loop {
        let waited = user_progs::uptime_ms().saturating_sub(started);
        if user_progs::package_claim(&lock, true) != user_abi::ERR_AGAIN {
            if by() == By::Settle || waited >= 60_000 || !interrupted(name) {
                return true;
            }
            user_progs::package_release(&lock);
        }
        if waited >= 900_000 {
            break;
        }
        if !said {
            said = true;
            Line::new().str("pkg: another pkg is working on ").str(name).str("; waiting for it").end();
        }
        user_progs::sleep_ms(200);
    }
    Line::new().str("pkg: ").str(name).str(" is still busy with another pkg; giving up").end();
    false
}

/// Осталась ли от выключенной машины неоконченная замена или удаление.
fn interrupted(name: &str) -> bool {
    exists(&journal_of(name)) || exists(&alloc::format!("{REGISTRY}/{name}.removing"))
}

fn owner(path: &str) -> Option<u32> {
    let mut info = Stat::default();
    (stat(path, &mut info) == 0).then_some(info.uid)
}

/// `pkg settle` работает от root, а реестр принадлежит первому человеку
/// машины: чужая запись не должна менять пакет, поставленный root.
fn may_settle(path: &str, name: &str) -> bool {
    match owner(path) {
        Some(0) => true,
        Some(uid) => owner(root_of(name).as_str()).is_none_or(|package| package == uid),
        None => false,
    }
}

/// Кто мешает менять файлы пакета: программы, работающие из него, или его
/// файл, открытый кем-то другим.
fn holders(name: &str) -> alloc::vec::Vec<(u32, alloc::string::String)> {
    let mut users = user_progs::package_users(name);
    if users.is_empty() {
        // SAFETY: the program is single-threaded; the buffer is free here.
        let buffer = unsafe { &mut *core::ptr::addr_of_mut!(OLD_MANIFEST) };
        if let Some(manifest) = read_registry(name, buffer) {
            for entry in manifest.files().flatten() {
                let path = alloc::format!("{OPT}/{name}/{}", entry.path);
                if user_progs::file_held(&path) {
                    users.push((0, path));
                    break;
                }
            }
        }
    }
    users
}

fn busy_now(name: &str) -> bool {
    !holders(name).is_empty()
}

/// Занят ли пакет. Закрывающейся программе - секунды: `pkg remove` сразу
/// после её окна не должен отказывать.
fn in_use(name: &str) -> bool {
    let started = user_progs::uptime_ms();
    while busy_now(name) {
        if by() != By::Person || user_progs::uptime_ms().saturating_sub(started) >= GRACE_MS {
            say_in_use(name);
            return true;
        }
        user_progs::sleep_ms(200);
    }
    false
}

fn say_in_use(name: &str) {
    for (task, path) in holders(name).iter().take(4) {
        if *task == 0 {
            Line::new().str("pkg: ").str(name).str(" is in use: ").str(path).str(" is open").end();
        } else {
            Line::new().str("pkg: ").str(name).str(" is in use by #").num(u64::from(*task)).str(" ").str(path).end();
        }
    }
    if by() == By::Person {
        Line::new().str("pkg: ").str(name).str(" was not changed: close the program first (or --force)").end();
    }
}

/// Имя программы для человека: «WordCraft» из «WordCraft — Документы» - в
/// строку уведомления помещается сорок знаков.
fn caption_of(name: &str) -> alloc::string::String {
    // SAFETY: the program is single-threaded; the buffer is free here.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(OLD_MANIFEST) };
    read_registry(name, buffer)
        .and_then(|manifest| manifest.field("caption").and_then(|caption| caption.split(" — ").next()).filter(|caption| !caption.is_empty()).map(alloc::string::String::from))
        .unwrap_or_else(|| alloc::string::String::from(name))
}

fn tell_in_use(name: &str, title: &str) {
    let caption = caption_of(name);
    let _ = user_progs::notify_post_as("Программы", title, &alloc::format!("Сначала закройте {caption}."));
    Line::new().str("pkg: told '").str(title).str("' for ").str(name).end();
}

/// Пакет занят: человеку - отказ, само обновление откладывает его.
fn occupied(path: &str, name: &str, version: &str, manifest: &Manifest<'_>) -> i64 {
    match by() {
        By::Person => IN_USE,
        By::Settle => DEFERRED,
        // Отложенное ставит root - и только то, что отложил root.
        By::Update | By::Later if user_progs::uid() != 0 => {
            Line::new().str("pkg: only the system (root) keeps updates for later; ").str(name).str(" was not changed").end();
            IN_USE
        }
        By::Update | By::Later => defer(path, name, version, manifest),
    }
}

/// Отложить обновление до закрытия программы: файл пакета переезжает в
/// [`PENDING`], качать его снова не придётся. Говорится один раз на версию.
fn defer(path: &str, name: &str, version: &str, manifest: &Manifest<'_>) -> i64 {
    let to = alloc::format!("{PENDING}/{name}.fpk");
    let note = alloc::format!("{PENDING}/{name}.manifest");
    let told = {
        // SAFETY: the program is single-threaded; the buffer is free here.
        let buffer = unsafe { &mut *core::ptr::addr_of_mut!(OLD_MANIFEST) };
        read_manifest_text(&note, 0, buffer).is_some_and(|old| old.text() == manifest.text())
    };
    if !ensure_tree(PENDING) || owner(PENDING) != Some(0) {
        Line::new().str("pkg: ").str(PENDING).str(" is not a directory of root; the update of ").str(name).str(" is not kept").end();
        return 1;
    }
    // Пока файла пакета нет, отложенного нет: манифест - первым, файл -
    // последним и сразу целым.
    remove(&to);
    remove(&note);
    let fd = create(&note, 0o644);
    let put = if fd >= 0 { write(fd, manifest.text().as_bytes()) } else { fd };
    if fd >= 0 {
        close(fd);
    }
    let mut code = if put == manifest.text().len() as i64 { 0 } else { put.min(-1) };
    if code == 0 && rename(path, &to) < 0 {
        code = copy_file(path, &to);
    }
    if code < 0 {
        remove(&note);
        Line::new().str("pkg: cannot keep the update of ").str(name).str(" in ").str(PENDING).str(" (error ").signed(code).str(")").end();
        return 1;
    }
    user_progs::sync();
    user_progs::package_pending_changed();
    Line::new().str("pkg: ").str(name).str(" ").str(version).str(" waits until the program is closed").end();
    if !told && by() == By::Update {
        let caption = caption_of(name);
        let title = alloc::format!("Обновление {caption} готово");
        let _ = user_progs::notify_post_as("Обновление программ", &title, "Встанет, когда вы закроете программу.");
    }
    DEFERRED
}

/// `0` или код отказа.
fn copy_file(from: &str, to: &str) -> i64 {
    let part = alloc::format!("{to}.part");
    let source = open(from);
    if source < 0 {
        return source;
    }
    remove(&part);
    let size = file_size(source);
    let mut code = if size > 0 { copy_out(source, 0, size as u64, &part, 0o644) } else { -1 };
    close(source);
    if code >= 0 {
        code = rename(&part, to);
    }
    if code < 0 {
        remove(&part);
    }
    code.min(0)
}

fn pending_newer_or_same(name: &str) -> bool {
    let installed = version_of(name);
    // SAFETY: the program is single-threaded; the buffer is free here.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(OLD_MANIFEST) };
    read_manifest_text(&alloc::format!("{PENDING}/{name}.manifest"), 0, buffer)
        .is_some_and(|manifest| manifest.version().is_ok_and(|waits| compare_versions(waits, installed.as_str()) != core::cmp::Ordering::Less))
}

/// Новее ли отложенное обновление, чем версия `version`.
fn pending_newer(name: &str, version: &str) -> bool {
    // SAFETY: the program is single-threaded; the buffer is free here.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(OLD_MANIFEST) };
    read_manifest_text(&alloc::format!("{PENDING}/{name}.manifest"), 0, buffer)
        .is_some_and(|manifest| manifest.version().is_ok_and(|waits| compare_versions(waits, version) == core::cmp::Ordering::Greater))
}

/// Отложенное обновление пакета больше не нужно.
fn drop_pending(name: &str) {
    let file = alloc::format!("{PENDING}/{name}.fpk");
    if exists(&file) {
        remove(&file);
        remove(&alloc::format!("{PENDING}/{name}.manifest"));
        user_progs::package_pending_changed();
    }
}

/// `/var/lib/pkg/<имя>.commit`: перестановка файлов начата. Первая строка -
/// кем подписан пакет, дальше - манифест новой версии.
fn journal_of(name: &str) -> alloc::string::String {
    alloc::format!("{REGISTRY}/{name}.commit")
}

fn write_journal(name: &str, sign: &str, text: &str) -> bool {
    let path = journal_of(name);
    let fresh = alloc::format!("{path}.new");
    remove(&fresh);
    let fd = create(&fresh, 0o644);
    if fd < 0 {
        return false;
    }
    let head = alloc::format!("sign={sign}\n");
    let good = write(fd, head.as_bytes()) == head.len() as i64 && write(fd, text.as_bytes()) == text.len() as i64;
    close(fd);
    remove(&path);
    good && rename(&fresh, &path) >= 0
}

fn end_journal(name: &str) {
    // Запись реестра - на диске раньше, чем исчезнет журнал.
    user_progs::sync();
    remove(&journal_of(name));
}

/// Имена файлов каталога с таким концом, без него.
fn names_in(dir: &str, suffix: &str) -> alloc::vec::Vec<alloc::string::String> {
    let mut out = alloc::vec::Vec::new();
    let fd = open(dir);
    if fd < 0 {
        return out;
    }
    let mut entry = Dirent::default();
    while readdir(fd, &mut entry) {
        if let Some(name) = entry.name().and_then(|name| name.strip_suffix(suffix)).filter(|name| fpk::is_safe_component(name)) {
            out.push(alloc::string::String::from(name));
        }
    }
    close(fd);
    out
}

/// Довести перестановку, оборванную выключением.
fn finish_update(name: &str) {
    let path = journal_of(name);
    if !operation(name) {
        return;
    }
    if !may_settle(&path, name) {
        Line::new().str("pkg: the journal of ").str(name).str(" is not its owner's; dropping it").end();
        remove(&path);
        return;
    }
    let by_root = owner(&path) == Some(0);
    let mut line = [0u8; 32];
    let fd = open(&path);
    let got = if fd >= 0 { read(fd, &mut line) } else { -1 };
    if fd >= 0 {
        close(fd);
    }
    let head = line[..usize::try_from(got).unwrap_or(0)].split(|byte| *byte == b'\n').next().unwrap_or(&[]);
    let sign = core::str::from_utf8(head).ok().and_then(|head| head.strip_prefix("sign="));
    // SAFETY: the program is single-threaded; `replace_files` takes the other
    // buffer.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
    let Some((sign, manifest)) = sign.and_then(|sign| Some((sign, read_manifest_text(&path, head.len() as u64 + 1, buffer)?))) else {
        Line::new().str("pkg: the journal of ").str(name).str(" is unreadable; dropping it").end();
        remove(&path);
        return;
    };
    user_progs::package_claim(name, true);
    let base = root_of(name).len();
    if !replace_files(name, &manifest, base) || !write_registry(name, manifest.text()) {
        Line::new().str("pkg: the interrupted update of ").str(name).str(" could not be finished; install the package again").end();
        return;
    }
    write_signature(name, sign);
    end_journal(name);
    user_progs::package_release(name);
    Line::new().str("pkg: finished the interrupted update of ").str(name).str(" to ").str(manifest.version().unwrap_or("?")).end();
    // Команду пакета, который ставил человек, root не исполняет.
    if by_root {
        setup(name, manifest.field("setup"));
    }
}

/// `pkg settle`: довести оборванное и поставить отложенное, что уже можно.
/// Запускает ядро - на загрузке до служб и когда программа закрылась.
fn settle() -> i64 {
    // SAFETY: the program is single-threaded.
    unsafe { BY = By::Settle };
    for name in names_in(REGISTRY, ".commit") {
        finish_update(&name);
    }
    for name in names_in(REGISTRY, ".removing") {
        if exists(registry_of(&name).as_str()) && may_settle(&alloc::format!("{REGISTRY}/{name}.removing"), &name) {
            Line::new().str("pkg: finishing the interrupted removal of ").str(&name).end();
            user_progs::package_claim(&name, true);
            remove_package(&name);
        } else {
            remove(&alloc::format!("{REGISTRY}/{name}.removing"));
        }
    }
    // Отложенное: пакет - после тех, на которых он стоит, драйверы - первыми
    // (`drvd` на загрузке их ждёт).
    let mut waiting: alloc::vec::Vec<(alloc::string::String, bool, alloc::vec::Vec<alloc::string::String>)> = names_in(PENDING, ".fpk")
        .into_iter()
        .map(|name| {
            // SAFETY: см. `MANIFEST`.
            let buffer = unsafe { &mut *core::ptr::addr_of_mut!(MANIFEST) };
            let manifest = read_manifest_text(&alloc::format!("{PENDING}/{name}.manifest"), 0, buffer);
            let driver = manifest.as_ref().is_some_and(|manifest| manifest.field("drives").is_some());
            let requires = manifest.map_or(alloc::vec::Vec::new(), |manifest| manifest.requires().map(alloc::string::String::from).collect());
            (name, driver, requires)
        })
        .collect();
    waiting.sort_by_key(|(_, driver, _)| !*driver);
    let mut left: alloc::vec::Vec<alloc::string::String> = waiting.iter().map(|(name, ..)| name.clone()).collect();
    loop {
        let Some(at) = waiting.iter().position(|(_, _, requires)| !requires.iter().any(|required| left.contains(required))) else { break };
        let (name, ..) = waiting.remove(at);
        let file = alloc::format!("{PENDING}/{name}.fpk");
        // Программу за это время удалили, поставили новее, или файл положил не
        // root.
        if !is_installed(&name) || !pending_newer_or_same(&name) || owner(&file) != Some(0) || owner(PENDING) != Some(0) {
            drop_pending(&name);
            left.retain(|have| *have != name);
            continue;
        }
        let caption = caption_of(&name);
        let code = install_file(&file);
        if code == DEFERRED {
            Line::new().str("pkg: ").str(&name).str(" is still in use; its update waits").end();
            continue;
        }
        drop_pending(&name);
        left.retain(|have| *have != name);
        let (title, body) = if code == 0 {
            (alloc::format!("{caption}: обновлено"), alloc::format!("Теперь версия {}.", version_of(&name).as_str()))
        } else {
            (alloc::format!("{caption}: не обновлено"), alloc::string::String::from("Прежняя версия работает, как раньше."))
        };
        let _ = user_progs::notify_post_as("Обновление программ", &title, &body);
    }
    0
}

/// Сравнить версии по частям между `.`, `-`, `+`, `_`: числа - как числа,
/// прочее - как строки (`1.10` новее `1.9`).
fn compare_versions(a: &str, b: &str) -> core::cmp::Ordering {
    use core::cmp::Ordering;
    let separators = |ch: char| matches!(ch, '.' | '-' | '+' | '_');
    let mut left = a.trim().split(separators);
    let mut right = b.trim().split(separators);
    loop {
        match (left.next(), right.next()) {
            (None, None) => return Ordering::Equal,
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (Some(x), Some(y)) => {
                let order = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    _ => x.cmp(y),
                };
                if order != Ordering::Equal {
                    return order;
                }
            }
        }
    }
}

// --- вспомогательное --------------------------------------------------------

fn read_header(fd: i64) -> Result<Header, i64> {
    let mut bytes = [0u8; fpk::HEADER_SIZE];
    let read_bytes = read_at(fd, 0, &mut bytes);
    if read_bytes != fpk::HEADER_SIZE as i64 {
        println("pkg: the file is shorter than a package header");
        return Err(1);
    }
    Header::parse(&bytes).map_err(|err| {
        Line::new()
            .str("pkg: ")
            .str(err.text())
            .end();
        1
    })
}

fn read_manifest<'a>(
    fd: i64,
    header: &Header,
    buffer: &'a mut [u8],
) -> Result<Manifest<'a>, i64> {
    let len = header.manifest_len as usize;
    if len > buffer.len() {
        println("pkg: the manifest is longer than this program can hold");
        return Err(1);
    }
    let read_bytes = read_at(fd, header.manifest_offset(), &mut buffer[..len]);
    if read_bytes != len as i64 {
        println("pkg: the manifest is truncated");
        return Err(1);
    }
    Manifest::parse(header, &buffer[..len]).map_err(|err| {
        Line::new()
            .str("pkg: ")
            .str(err.text())
            .end();
        1
    })
}

/// Перелить кусок контейнера в файл на диске.
///
/// Возвращает записанное или отрицательный код. Читается по частям намеренно:
/// пакет бывает в десятки мегабайт, а памяти у программы полмегабайта на всё.
fn copy_out(source: i64, offset: u64, size: u64, path: &str, mode: u16) -> i64 {
    // Права берутся из манифеста — иначе программа легла бы без бита исполнения
    // и не запустилась бы. Занятое имя здесь отказ, а не «обрежу и открою»:
    // пакет, ставящийся поверх чужого файла, — это не установка, а порча.
    let fd = create(path, mode);
    if fd < 0 {
        return fd;
    }
    // SAFETY: программа однопоточна; буфер свободен на время этого вызова.
    let chunk = unsafe { &mut *core::ptr::addr_of_mut!(CHUNK) };

    let mut left = size;
    let mut at = offset;
    while left > 0 {
        let want = left.min(chunk.len() as u64) as usize;
        let got = read_at(source, at, &mut chunk[..want]);
        if got <= 0 {
            close(fd);
            return -1;
        }
        let got = got as usize;
        let put = write(fd, &chunk[..got]);
        if put != got as i64 {
            close(fd);
            // Код отказа записи (12.11): «не смог записать» без причины не
            // отличает конец места от сбоя тома.
            return if put < 0 { put } else { -2 };
        }
        at += got as u64;
        left -= got as u64;
    }
    close(fd);
    size as i64
}

/// Создать каталог вместе со всеми недостающими звеньями пути.
fn ensure_tree(path: &str) -> bool {
    let mut at = 1usize;
    let mut built = Path::new();
    if !built.push("/") {
        return false;
    }
    while at <= path.len() {
        let cut = path[at..].find('/').map_or(path.len(), |offset| at + offset);
        let component = &path[at..cut];
        if !component.is_empty() {
            if !built.join(component) {
                return false;
            }
            // `ERR_EXISTS` — не отказ: каталог уже есть, и это то, чего мы
            // добивались.
            if mkdir(built.as_str(), 0o755) < 0 && !exists(built.as_str()) {
                return false;
            }
        }
        at = cut + 1;
    }
    true
}

/// Каталог последнего файла, для которого звенья пути уже созданы (12.11).
///
/// Файлы манифеста идут подряд по каталогам; без этой памяти каждый файл
/// звал `mkdir` на каждое звено пути — тысячи вызовов на большом пакете, и
/// каждый из них ядро завершает сбросом тома.
static mut LAST_DIR: [u8; 1024] = [0; 1024];
static mut LAST_DIR_LEN: usize = 0;

/// Создать каталоги для файла, чей путь уже собран, начиная с `base`.
fn ensure_parents(path: &str, base: usize) -> bool {
    let dir = path.rfind('/').map_or("", |cut| &path[..cut]);
    // SAFETY: программа однопоточна.
    let (last, last_len) = unsafe { (&mut *core::ptr::addr_of_mut!(LAST_DIR), &mut *core::ptr::addr_of_mut!(LAST_DIR_LEN)) };
    if !dir.is_empty() && *last_len == dir.len() && &last[..*last_len] == dir.as_bytes() {
        return true;
    }
    let mut at = base;
    while let Some(cut) = path[at..].find('/') {
        let end = at + cut;
        // Звено, которое — начало запомненного каталога, уже есть.
        let known = *last_len >= end
            && &last[..end] == path[..end].as_bytes()
            && (*last_len == end || last[end] == b'/');
        if !known && mkdir(&path[..end], 0o755) < 0 && !exists(&path[..end]) {
            return false;
        }
        at = end + 1;
    }
    if dir.len() <= last.len() {
        last[..dir.len()].copy_from_slice(dir.as_bytes());
        *last_len = dir.len();
    }
    true
}

fn exists(path: &str) -> bool {
    let mut info = Stat::default();
    stat(path, &mut info) == 0
}

fn is_plain_file(path: &str) -> bool {
    let mut info = Stat::default();
    stat(path, &mut info) == 0 && info.kind == user_abi::KIND_FILE
}

/// Installed = the registry entry AND the package's /opt/<name> tree. A
/// `pkg remove` cut short (QEMU killed before the cache reached the disk,
/// reg30 30.11: debian) can leave the entry without the files; such a stale
/// entry would block every package that requires this one, so it is dropped
/// here, with a line saying so.
fn is_installed(name: &str) -> bool {
    let registry = registry_of(name);
    if !exists(registry.as_str()) {
        return false;
    }
    if exists(root_of(name).as_str()) {
        return true;
    }
    let dropped = remove(registry.as_str()) >= 0;
    Line::new()
        .str("pkg: ")
        .str(name)
        .str(if dropped {
            ": stale registry entry removed (/opt/"
        } else {
            ": stale registry entry (cannot remove it; /opt/"
        })
        .str(name)
        .str(" is gone)")
        .end();
    false
}

fn root_of(name: &str) -> Path {
    let mut path = Path::new();
    path.push(OPT);
    path.join(name);
    path
}

fn registry_of(name: &str) -> Path {
    let mut path = Path::new();
    path.push(REGISTRY);
    path.join(name);
    path.push(".pkg");
    path
}

/// Записать манифест в реестр.
fn write_registry(name: &str, text: &str) -> bool {
    let path = registry_of(name);
    // Обновление (14.12): новая запись пишется рядом и встаёт на место
    // прежней только целой.
    let mut fresh = registry_of(name);
    if !fresh.push(".new") {
        return false;
    }
    remove(fresh.as_str());
    // `0644`: запись реестра читают все (`pkg list` работает от любого имени),
    // а меняет только тот, кто ставит.
    let fd = create(fresh.as_str(), 0o644);
    if fd < 0 {
        return false;
    }
    let ok = write(fd, text.as_bytes()) == text.len() as i64;
    close(fd);
    if !ok {
        remove(fresh.as_str());
        return false;
    }
    remove(path.as_str());
    rename(fresh.as_str(), path.as_str()) >= 0
}

/// `/var/lib/pkg/<имя>.sig`: `trusted`, `developer` или `unsigned` (21.12).
fn write_signature(name: &str, word: &str) {
    let path = alloc::format!("{REGISTRY}/{name}.sig");
    remove(&path);
    let fd = create(&path, 0o644);
    if fd >= 0 {
        write(fd, word.as_bytes());
        write(fd, b"\n");
        close(fd);
    }
}

/// Строка `<имя> <версия>` в конец `/var/lib/pkg/removed.log` (21.12).
fn note_removed(name: &str, version: &str) {
    let path = alloc::format!("{REGISTRY}/removed.log");
    let fd = user_progs::open_write(&path, true, false);
    if fd >= 0 {
        user_progs::seek(fd, 0, user_progs::SEEK_END);
        write(fd, alloc::format!("{name} {version}\n").as_bytes());
        close(fd);
    }
}

/// Прочитать запись реестра как манифест.
///
/// Заголовка у записи нет — это чистый текст, — поэтому сумма подставляется по
/// самому тексту: проверять реестр контрольной суммой пакета было бы нечем, а
/// разбор манифеста требует заголовка. Порча реестра ловится не здесь, а
/// проверкой файлов: испорченная запись даст пути, которых нет.
fn read_registry<'a>(name: &str, buffer: &'a mut [u8]) -> Option<Manifest<'a>> {
    read_manifest_text(registry_of(name).as_str(), 0, buffer)
}

/// То же для любого файла с текстом манифеста, начиная с байта `skip`.
fn read_manifest_text<'a>(path: &str, skip: u64, buffer: &'a mut [u8]) -> Option<Manifest<'a>> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    if skip > 0 {
        user_progs::seek(fd, skip as i64, user_progs::SEEK_SET);
    }
    let mut filled = 0usize;
    loop {
        if filled == buffer.len() {
            break;
        }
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
        // Подписи у записи реестра нет и быть не может: это не контейнер, а
        // сохранённый манифест уже установленного пакета. Заголовок здесь —
        // способ переиспользовать разбор, а не описание файла.
        signature_algorithm: 0,
        signature_len: 0,
        signature: [0u8; fpk::SIGNATURE_SIZE],
    };
    Manifest::parse(&header, &buffer[..filled]).ok()
}

/// Версия установленного пакета — строкой, пригодной для печати.
fn version_of(name: &str) -> Path {
    let mut line = [0u8; 512];
    let path = registry_of(name);
    let fd = open(path.as_str());
    let mut out = Path::new();
    if fd < 0 {
        out.push("(unreadable)");
        return out;
    }
    let got = read(fd, &mut line);
    close(fd);
    if got <= 0 {
        out.push("(unreadable)");
        return out;
    }
    let text = core::str::from_utf8(&line[..got as usize]).unwrap_or("");
    for entry in text.lines() {
        if let Some(value) = entry.trim().strip_prefix("version=") {
            out.push(value.trim());
            return out;
        }
    }
    out.push("(no version)");
    out
}

/// Скопировать имя в буфер вызывающего.
///
/// Нужно ровно затем, чтобы имя пережило следующий `readdir`: запись каталога
/// приезжает в одну и ту же структуру, и срез поверх неё указывает на имя
/// **следующего** файла, как только цикл сделает шаг.
fn keep<'a>(name: &str, buffer: &'a mut [u8]) -> Option<&'a str> {
    if name.len() > buffer.len() {
        return None;
    }
    buffer[..name.len()].copy_from_slice(name.as_bytes());
    core::str::from_utf8(&buffer[..name.len()]).ok()
}

/// Подписан ли пакет ключом, которому верит эта система.
///
/// Подписывается заголовок и манифест (`fpk::signed_digest`); нагрузка входит
/// в подпись через свои SHA-256, записанные в манифесте, — их сверяет разбор
/// при чтении файлов.
/// The driver developer mode (21.12, `ddk devmode on`): the kernel wrote
/// `/etc/ddk.cfg` (`devmode=1`, `key=<64 hex>`) after the person confirmed it
/// on the screen. That key signs only packages `ddk-*` built on this machine by
/// `ddk run`; it is made on this machine and trusted only here.
fn signed_by_developer(fd: i64, header: &Header, manifest: &[u8], name: &str) -> bool {
    if !name.starts_with("ddk-") || header.signature_algorithm != fpk::SIGNATURE_ED25519 {
        return false;
    }
    let cfg = open("/etc/ddk.cfg");
    if cfg < 0 {
        return false;
    }
    let mut text = [0u8; 512];
    let got = read(cfg, &mut text);
    close(cfg);
    let Ok(text) = core::str::from_utf8(&text[..got.max(0) as usize]) else {
        return false;
    };
    let field = |key: &str| text.lines().map(str::trim).find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix('=')));
    if field("devmode") != Some("1") {
        return false;
    }
    let Some(key) = field("key").and_then(osupdate::from_hex::<32>) else {
        return false;
    };
    let mut head = [0u8; fpk::HEADER_SIZE];
    if read_at(fd, 0, &mut head) != fpk::HEADER_SIZE as i64 {
        return false;
    }
    let digest = fpk::signed_digest(&head, manifest);
    let signature = &header.signature[..usize::from(header.signature_len).min(header.signature.len())];
    osupdate::keys::verifies(&digest, signature, &[key])
}

fn signed_by_trusted(fd: i64, header: &Header, manifest: &[u8]) -> bool {
    if header.signature_algorithm != fpk::SIGNATURE_ED25519 {
        return false;
    }
    let mut head = [0u8; fpk::HEADER_SIZE];
    if read_at(fd, 0, &mut head) != fpk::HEADER_SIZE as i64 {
        return false;
    }
    let digest = fpk::signed_digest(&head, manifest);
    let signature = &header.signature[..usize::from(header.signature_len).min(header.signature.len())];

    let keys = open("/os-keys");
    if keys < 0 {
        return false;
    }
    // SAFETY: программа однопоточна.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(KEYFILE) };
    let got = read(keys, buffer);
    close(keys);
    let Ok(text) = core::str::from_utf8(&buffer[..got.max(0) as usize]) else {
        return false;
    };
    Trusted::parse(text).verifies(&digest, signature)
}
