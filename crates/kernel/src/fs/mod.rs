//! Реализации конкретных файловых систем.
//!
// Заголовок тома разбирается целиком, хотя используется пока не всё: неполный
// разбор означал бы, что противоречивый образ проходит проверку. То же
// обоснование, что в `vfs`.
#![allow(dead_code)]
//!
//! Модуль отделён от [`crate::vfs`] намеренно: там живёт контракт (трейты
//! [`BlockDevice`](crate::vfs::BlockDevice), [`Node`](crate::vfs::Node),
//! [`FileSystem`](crate::vfs::FileSystem)) и то, что нужно всем реализациям —
//! разбор путей и RAM-диск; здесь — сами реализации. Пока их одна, FAT32, но по
//! дорожной карте рядом встанет собственная inode-based ФС, и разводить их
//! задним числом дороже, чем сразу.
//!
//! Всё, что читается с носителя, — внешние данные. Разбор устроен так, чтобы
//! испорченный образ приводил к [`VfsError::Corrupt`](crate::vfs::VfsError), а
//! не к панике или зацикливанию ядра.
//!
//! # Два входа: с проверкой прав и без
//!
//! [`resolve_as`] спрашивает права у каждого каталога на пути и у самого узла;
//! [`read`] и [`list`] не спрашивают ничего. Это не две степени аккуратности, а
//! два разных вызывающих. Первый — системный вызов пользовательской программы,
//! то есть недоверенная сторона. Второй — код ядра: оболочка, файловый
//! менеджер, чтение `/etc/passwd` при загрузке. Проверять код ядра значило бы
//! проверять того, кто в любом случае может прочитать диск сектор за сектором;
//! граница проходит по кольцу привилегий, а не по слою кода. Подробнее — в
//! [`crate::vfs::perm`].

pub mod btrfsfs;
pub mod exfatfs;
pub mod ext2fs;
pub mod fat;
pub mod isofs;
// Блокировки файлов (08.11.2026): fcntl F_*LK и flock для всех программ.
pub mod locks;
pub mod netfs;
// Наблюдение за каталогами (20.11): события создания, удаления, записи.
pub mod notify;
// NTFS (22.12): флешки и диски Windows, чтение и запись.
pub mod ntfsfs;
pub mod orphan;
pub mod ramvol;
pub mod union;

pub use btrfsfs::BtrfsFs;
pub use exfatfs::ExfatFs;
pub use ext2fs::Ext2Fs;
pub use fat::Fat32;
pub use isofs::IsoFs;
pub use ntfsfs::NtfsFs;

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::sync::Mutex;
use crate::vfs::perm::{Access, Credentials, permits};
use crate::vfs::{DirEntry, FileSystem, Node, NodeKind, VfsError, VfsResult};

/// Одна точка монтирования.
///
/// # Почему таблица появилась только сейчас
///
/// Потому что до фазы 32 второй файловой системы не было. Заготовка под таблицу
/// монтирования, сделанная заранее, была бы обещанием — «пространство имён
/// устроено так-то», — которое никто не проверял; теперь у неё есть ровно один
/// потребитель и ровно одна форма, продиктованная им.
///
/// # Как устроено сопоставление
///
/// Префикс — начало пути (`/etc`). А вот что уезжает в саму ФС, зависит от
/// того, как том устроен внутри, и случаев ровно два:
///
/// * **том несёт префикс у себя** — путь уезжает **целиком**. Так смонтирован
///   раздел состояния: у него внутри настоящие `/etc`, `/home`, `/var` и
///   `/opt`, то есть его собственное дерево совпадает с тем, что он
///   обслуживает, и резать путь значило бы искать `/passwd` там, где лежит
///   `/etc/passwd`;
/// * **корень тома и есть точка монтирования** — префикс отрезается. Так
///   смонтирован раздел данных: том сделан чужой программой, и требовать от
///   человека, чтобы его файлы лежали внутри каталога с именем `data`, — это
///   обязательство, которого ни одна файловая система не накладывает.
///
/// До фазы 49 второго случая не было, и путь резать было негде. Теперь он есть,
/// и различие записано полем, а не подразумевается: молчаливое «наверное,
/// целиком» стоило бы тома, который смонтирован и при этом пуст.
struct Mount {
    /// Начало пути без завершающей косой: `""` у корня, `"/etc"` у ветки.
    prefix: &'static str,
    /// Что отрезать от пути, прежде чем отдать его тому. Пусто — не резать.
    strip: &'static str,
    fs: Arc<dyn FileSystem>,
}

/// Смонтированные файловые системы, в порядке от длинного префикса к короткому.
///
/// Порядок держится при вставке, а не при поиске: путь `/etc/passwd` подходит и
/// под `/etc`, и под корень, и выбрать надо первое. Сортировка при каждом
/// обращении к файлу стоила бы дороже, чем один раз при монтировании.
static MOUNTS: Mutex<Vec<Mount>> = Mutex::new(Vec::new());

/// Запомнить смонтированную ФС как корневую.
pub fn set_root(fs: Box<dyn FileSystem>) {
    mount_at("", Arc::from(fs));
}

/// Смонтировать ФС по префиксу пути.
///
/// Принимает **`Arc`, а не `Box`**, и это не мелочь. Раздел состояния
/// обслуживает пять веток, и передай мы сюда пять коробок с клонами одного и
/// того же тома, получилось бы пять разных `Arc` — то есть пять «разных» томов
/// для всякого, кто сравнивает их по указателю. `fsck` проверял бы один том
/// пять раз и печатал одни и те же находки пятикратно, а выключение записывало
/// бы «закрыт чисто» пять раз подряд. Ровно это и происходило, пока подпись
/// была другой.
///
/// Повторное монтирование того же префикса заменяет прежнюю: так корень с диска
/// сменяет образ initrd, не оставляя за собой второй записи.
pub fn mount_at(prefix: &'static str, fs: Arc<dyn FileSystem>) {
    insert_mount(prefix, "", fs);
}

/// Смонтировать ФС так, что её корень — и есть эта точка.
///
/// Отличается от [`mount_at`] ровно одним: путь, уходящий в том, теряет
/// префикс. `/data/notes.txt` станет `/notes.txt`, потому что на самом томе
/// никакого `data` нет и быть не должно — см. [`Mount`].
pub fn mount_volume_at(prefix: &'static str, fs: Arc<dyn FileSystem>) {
    insert_mount(prefix, prefix, fs);
}

/// Наложить каталог `prefix` тома `upper` на тот же каталог того, кто его
/// обслуживает сейчас (14.12, `/media`: пакеты на разделе состояния поверх
/// `/media` слота) - см. [`union`]. Обслуживает не корень с полными путями -
/// не накладывается (`false`).
pub fn mount_union_at(prefix: &'static str, upper: Arc<dyn FileSystem>) -> bool {
    let Some((lower, strip)) = for_path(prefix) else { return false };
    if !strip.is_empty() {
        return false;
    }
    mount_at(prefix, Arc::new(union::UnionFs::new(prefix, upper, lower)));
    true
}

/// Снять ФС с префикса (фаза 68n: выдернутая флешка). Открытые на ней
/// файлы держат том сами и дальше получают ошибки устройства.
pub fn unmount(prefix: &str) {
    MOUNTS.lock().retain(|mount| mount.prefix != prefix);
}

fn insert_mount(prefix: &'static str, strip: &'static str, fs: Arc<dyn FileSystem>) {
    let mut mounts = MOUNTS.lock();
    mounts.retain(|mount| mount.prefix != prefix);
    // Место находится по длине префикса: длинные впереди. `Vec::insert`, а не
    // сортировка, — таблица из пяти записей, и заводить ради неё порядок,
    // который надо поддерживать отдельно, незачем.
    let at = mounts
        .iter()
        .position(|mount| mount.prefix.len() < prefix.len())
        .unwrap_or(mounts.len());
    // Отказ выделения не должен ронять ядро: том просто не смонтируется, и об
    // этом скажет вызывающий.
    if mounts.try_reserve(1).is_err() {
        return;
    }
    mounts.insert(at, Mount { prefix, strip, fs });
}

/// Путь в том виде, в каком его видит сам том.
///
/// Пустой остаток превращается в `"/"`: `/data` — это корень тома, а не
/// пустое имя, на котором разбор пути споткнётся.
fn inside<'a>(strip: &str, path: &'a str) -> &'a str {
    if strip.is_empty() {
        return path;
    }
    match path.strip_prefix(strip) {
        Some(rest) if rest.is_empty() => "/",
        Some(rest) => rest,
        // Сюда не попасть: префикс проверен `covers` до того, как том выбран.
        // Отдать путь целиком безопаснее, чем отрезать наугад.
        None => path,
    }
}

/// Какая ФС отвечает за этот путь.
///
/// Возвращается `Arc`, а не ссылка под локом, и это важно: файловая система
/// читает диск, а чтение диска ждёт прерывания — держать в это время лок
/// таблицы монтирования значило бы остановить всех остальных на время
/// обращения к носителю.
fn for_path(path: &str) -> Option<(Arc<dyn FileSystem>, &'static str)> {
    let mounts = MOUNTS.lock();
    mounts
        .iter()
        .find(|mount| covers(mount.prefix, path))
        .map(|mount| (Arc::clone(&mount.fs), mount.strip))
}

/// Обслуживает ли префикс этот путь.
///
/// `/etc` обслуживает `/etc` и `/etc/passwd`, но не `/etcetera`: совпадение
/// по началу строки без проверки границы компонента — классическая ошибка, и
/// стоит она чужого файла, прочитанного вместо своего.
fn covers(prefix: &str, path: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    let Some(rest) = path.strip_prefix(prefix) else {
        return false;
    };
    rest.is_empty() || rest.starts_with('/')
}

/// Том, смонтированный ровно в `prefix` (21.12, «Управление дисками»:
/// расширить раздел состояния на ходу, отключить свой том).
#[must_use]
pub fn volume_at(prefix: &str) -> Option<Arc<dyn FileSystem>> {
    MOUNTS.lock().iter().find(|mount| mount.prefix == prefix).map(|mount| Arc::clone(&mount.fs))
}

/// Держит ли какой-нибудь смонтированный том долгая операция прямо сейчас.
///
/// Для задачи стола (09.12, Роман: запись на диск, отмена — и весь экран
/// встал): композитор не имеет права спать на замке тома, который держит чужая
/// запись или удаление. Его опросные шаги (каталог стола, обои, значки
/// пакетов) спрашивают это и откладываются на следующий кадр. Замки таблицы
/// монтирования здесь берутся на миг, без обращения к носителю.
#[must_use]
pub fn any_busy() -> bool {
    let volumes: Vec<Arc<dyn FileSystem>> = match MOUNTS.try_lock() {
        Some(mounts) => mounts.iter().map(|mount| Arc::clone(&mount.fs)).collect(),
        // Таблицу кто-то правит: считаем занятым, спросим в следующий раз.
        None => return true,
    };
    volumes.iter().any(|fs| fs.busy())
}

/// Сделать что-нибудь с корневой ФС. `None`, если ничего не смонтировано.
///
/// Замыкание исполняется **без** лока таблицы монтирования, но сама ФС внутри
/// себя запирается как ей нужно.
pub fn with_root<R>(f: impl FnOnce(&dyn FileSystem) -> R) -> Option<R> {
    let (fs, _) = for_path("/")?;
    Some(f(&*fs))
}

/// Сделать что-нибудь с той ФС, которая отвечает за путь.
///
/// Замыканию достаётся **путь внутри тома**, а не тот, что пришёл снаружи. Это
/// не удобство: единственный способ забыть про отрезание префикса — иметь под
/// рукой оба пути, и подпись устроена так, чтобы такого выбора не было.
pub fn with_fs<R>(path: &str, f: impl FnOnce(&dyn FileSystem, &str) -> R) -> Option<R> {
    let (fs, strip) = for_path(path)?;
    let inner = inside(strip, path);
    Some(f(&*fs, inner))
}

/// Перечислить смонтированное: префикс и имя ФС.
///
/// Нужно оболочке и загрузке: «система работает» и «состояние на своём разделе»
/// — разные утверждения, и второе обязано быть видно строкой, а не
/// подразумеваться по тому, что файлы читаются.
pub fn mounted() -> Vec<(&'static str, &'static str)> {
    let mounts = MOUNTS.lock();
    let mut out = Vec::new();
    if out.try_reserve_exact(mounts.len()).is_err() {
        return Vec::new();
    }
    // Обратный порядок: корень первым, ветки за ним — так это читает человек.
    for mount in mounts.iter().rev() {
        out.push((mount.prefix, mount.fs.name()));
    }
    out
}

/// Точки монтирования с файловой системой и местом (всего, свободно; `None` —
/// том о месте не знает): для «Этого компьютера» в «Файлах» (`SYS_MOUNTS`).
pub fn mounted_space() -> Vec<(&'static str, &'static str, Option<(u64, u64)>, Option<alloc::string::String>)> {
    // Спрашивать тома — после замка таблицы, как у [`space`].
    let volumes: Vec<(&'static str, Arc<dyn FileSystem>)> =
        MOUNTS.lock().iter().rev().map(|mount| (mount.prefix, Arc::clone(&mount.fs))).collect();
    volumes.into_iter().map(|(prefix, fs)| (prefix, fs.name(), fs.space(), fs.label())).collect()
}

/// Место на томах, куда пишут: первая точка монтирования тома, всего и
/// свободно (фаза 69b, «Параметры» → «Хранилище»).
///
/// Ветки раздела состояния (`/etc`, `/home`, `/var`, `/opt`) — один том, и
/// показывать его четыре раза значило бы обещать четыре диска.
pub fn space() -> Vec<(&'static str, u64, u64)> {
    // Спрашивать тома — после замка таблицы: том берёт свой замок, и держать
    // их вложенно незачем.
    let volumes: Vec<(&'static str, Arc<dyn FileSystem>)> =
        MOUNTS.lock().iter().rev().map(|mount| (mount.prefix, Arc::clone(&mount.fs))).collect();
    let mut out: Vec<(&'static str, u64, u64)> = Vec::new();
    for (prefix, fs) in volumes {
        let Some((total, free)) = fs.space() else {
            continue;
        };
        if out.iter().any(|(_, t, f)| *t == total && *f == free) {
            continue;
        }
        if out.try_reserve(1).is_err() {
            break;
        }
        let point = if prefix.is_empty() { "/" } else { prefix };
        out.push((point, total, free));
    }
    out
}

/// Найти узел по пути, проверяя права на каждом шаге.
///
/// Проверяется не только сам файл. Чтобы дойти до `/root/notes.txt`, нужно
/// пройти сквозь `/` и `/root`, а для этого нужен бит поиска
/// ([`Access::SEARCH`]) на каждом из них. Каталог `0700`, принадлежащий чужому,
/// закрывает всё, что внутри, — сколько бы прав ни стояло на самих файлах. Без
/// прохода по каталогам проверка выглядела бы работающей и не работала бы:
/// установщик выставляет права именно так, как это принято в Unix, то есть
/// рассчитывая на такую семантику.
///
/// Внешний `None` означает «ничего не смонтировано»: это не отказ в правах и не
/// отсутствие файла, и путать их нельзя.
pub fn resolve_as(
    cred: Credentials,
    path: &str,
    want: Access,
) -> Option<VfsResult<Box<dyn Node>>> {
    with_fs(path, |fs, inner| {
        let mut node = fs.root()?;
        for component in crate::vfs::path::components(inner)? {
            // Право пройти спрашивается у каталога, в котором мы стоим, — до
            // того, как станет известно, есть ли там такое имя. Иначе ответ
            // «нет такого файла» рассказывал бы о содержимом каталога, в
            // который спрашивающему не дали заглянуть.
            if !permits(cred, &node.metadata(), Access::SEARCH) {
                return Err(VfsError::PermissionDenied);
            }
            node = node.lookup(component)?;
        }
        if !permits(cred, &node.metadata(), want) {
            return Err(VfsError::PermissionDenied);
        }
        Ok(node)
    })
}

/// Разделить путь на «каталог» и «последнее имя».
///
/// Создание и удаление работают не с путём целиком, а с именем внутри
/// каталога: право спрашивается у **каталога**, а не у того, чего в нём пока
/// нет либо уже не будет.
fn split_parent(path: &str) -> VfsResult<(&str, &str)> {
    let trimmed = path.trim_end_matches('/');
    let (parent, name) = match trimmed.rsplit_once('/') {
        Some((parent, name)) => (parent, name),
        None => ("", trimmed),
    };
    if name.is_empty() || name == "." || name == ".." {
        return Err(VfsError::BadPath);
    }
    Ok((if parent.is_empty() { "/" } else { parent }, name))
}

/// Создать файл по пути от имени `cred`.
///
/// Право писать спрашивается у каталога — там, где появляется новая запись.
/// Прав на сам файл не существует: его ещё нет.
pub fn create_as(cred: Credentials, path: &str, mode: u16) -> Option<VfsResult<Box<dyn Node>>> {
    let (parent, name) = match split_parent(path) {
        Ok(pair) => pair,
        Err(err) => return Some(Err(err)),
    };
    let dir = match resolve_as(cred, parent, Access::WRITE)? {
        Ok(dir) => dir,
        Err(err) => return Some(Err(err)),
    };
    let created = dir.create(name, mode, cred.uid, cred.gid);
    if created.is_ok() {
        notify::emit(path, notify::CREATE);
    }
    Some(created)
}

/// Создать каталог по пути от имени `cred`.
/// Сменить права файла `path` (фаза 74): владельцу и root.
pub fn chmod_as(cred: Credentials, path: &str, mode: u16) -> Option<VfsResult<()>> {
    let node = match resolve_as(cred, path, Access::NONE)? {
        Ok(node) => node,
        Err(err) => return Some(Err(err)),
    };
    Some(chmod_node(cred, &*node, mode))
}

/// Сменить права узла: владельцу и root.
pub fn chmod_node(cred: Credentials, node: &dyn Node, mode: u16) -> VfsResult<()> {
    if cred.uid != 0 && node.metadata().uid != cred.uid {
        return Err(VfsError::PermissionDenied);
    }
    node.chmod(mode)
}

/// Set the access/modification time of a node (24.11, `utimensat`): owner
/// and root, as `chmod` (Linux also lets a writer set «now»; programs here
/// set times of files they made, so the owner rule covers them).
pub fn set_times_node(cred: Credentials, node: &dyn Node, atime: Option<u32>, mtime: Option<u32>) -> VfsResult<()> {
    if cred.uid != 0 && node.metadata().uid != cred.uid {
        return Err(VfsError::PermissionDenied);
    }
    node.set_times(atime, mtime)
}

pub fn mkdir_as(cred: Credentials, path: &str, mode: u16) -> Option<VfsResult<()>> {
    let (parent, name) = match split_parent(path) {
        Ok(pair) => pair,
        Err(err) => return Some(Err(err)),
    };
    let dir = match resolve_as(cred, parent, Access::WRITE)? {
        Ok(dir) => dir,
        // Имя уже есть — «существует», а не «нет прав», даже если писать в
        // каталог нельзя: так отвечают POSIX и Linux, и на этом стоит всякий,
        // кто создаёт путь по частям. `SDL_GetPrefPath` создаёт
        // `~/.local/share/…` начиная с `/home`, и отказ «нет прав» на
        // существующем `/home` обрывал его целиком (фаза 68f). Видно имя
        // только тому, кому родитель открыт на поиск, — проверка та же.
        Err(VfsError::PermissionDenied) => {
            return Some(match resolve_as(cred, path, Access::NONE)? {
                Ok(_) => Err(VfsError::Exists),
                Err(_) => Err(VfsError::PermissionDenied),
            });
        }
        Err(err) => return Some(Err(err)),
    };
    let made = dir.mkdir(name, mode, cred.uid, cred.gid).map(|_| ());
    if made.is_ok() {
        notify::emit(path, notify::CREATE | notify::ISDIR);
    }
    Some(made)
}

/// Удалить файл или пустой каталог по пути от имени `cred`.
///
/// Что именно удалять, решает не вызывающий, а тип того, что нашлось: два
/// вызова на одно действие означали бы, что `rm` каталога отказывает не потому,
/// что каталог не пуст, а потому, что человек выбрал не ту команду.
pub fn remove_as(cred: Credentials, path: &str) -> Option<VfsResult<()>> {
    let (parent, name) = match split_parent(path) {
        Ok(pair) => pair,
        Err(err) => return Some(Err(err)),
    };
    let dir = match resolve_as(cred, parent, Access::WRITE)? {
        Ok(dir) => dir,
        Err(err) => return Some(Err(err)),
    };
    let kind = match dir.lookup(name) {
        Ok(node) => node.metadata().kind,
        Err(err) => return Some(Err(err)),
    };
    let removed = match kind {
        NodeKind::Directory => dir.rmdir(name),
        NodeKind::File => dir.unlink(name),
    };
    if removed.is_ok() {
        notify::emit(path, notify::DELETE | if kind == NodeKind::Directory { notify::ISDIR } else { 0 });
    }
    Some(removed)
}

/// Переименовать файл или каталог от имени `cred`.
///
/// Право писать спрашивается у **обоих** каталогов: имя исчезает в одном и
/// появляется в другом, и каждое из этих действий — запись в свой каталог. Прав
/// на сам файл не требуется, ровно как в Unix: переименование меняет запись
/// каталога, а не содержимое.
///
/// Оба вопроса задаются до того, как файловая система что-нибудь сделает.
/// Порядок обязателен: отказ на середине оставил бы файл видимым под двумя
/// именами или ни под одним.
pub fn rename_as(cred: Credentials, old: &str, new: &str) -> Option<VfsResult<()>> {
    let (old_parent, _) = match split_parent(old) {
        Ok(pair) => pair,
        Err(err) => return Some(Err(err)),
    };
    let (new_parent, _) = match split_parent(new) {
        Ok(pair) => pair,
        Err(err) => return Some(Err(err)),
    };

    // Узлы каталогов дальше не нужны — нужен ответ «пустят ли». Сама операция
    // идёт через файловую систему, потому что затрагивает оба каталога сразу.
    if let Err(err) = resolve_as(cred, old_parent, Access::WRITE)? {
        return Some(Err(err));
    }
    if let Err(err) = resolve_as(cred, new_parent, Access::WRITE)? {
        return Some(Err(err));
    }

    // Переименование через границу монтирования — отказ, а не молчаливое
    // копирование. Причина не в лени: `rename` обещает, что содержимое не
    // читается и не пишется, а перенос между томами — это чтение и запись
    // целиком, то есть другая операция с другой ценой и другими способами
    // не удаться. Ровно так же ведёт себя `rename(2)` в Unix (`EXDEV`).
    let (Some((source, strip)), Some((target, other))) = (for_path(old), for_path(new)) else {
        return None;
    };
    // Один и тот же том, смонтированный дважды по-разному, — это две границы
    // монтирования, а не одна: `strip` у них разный, и путь внутри тома тоже.
    if !Arc::ptr_eq(&source, &target) || strip != other {
        return Some(Err(VfsError::Unsupported));
    }
    let renamed = source.rename(inside(strip, old), inside(strip, new));
    if renamed.is_ok() {
        let dir = resolve_as(cred, new, Access::NONE).and_then(Result::ok).is_some_and(|node| node.metadata().kind == NodeKind::Directory);
        notify::emit_rename(old, new, dir);
    }
    Some(renamed)
}

/// Лежат ли два пути на одном томе под одной точкой монтирования: только
/// тогда возможна жёсткая ссылка (иначе `EXDEV`, 14.12).
pub fn same_mount(a: &str, b: &str) -> bool {
    match (for_path(a), for_path(b)) {
        (Some((one, strip)), Some((other, strip_other))) => Arc::ptr_eq(&one, &other) && strip == strip_other,
        _ => false,
    }
}

/// Жёсткая ссылка `new` на файл `old` от имени `cred` (14.12, `link(2)`).
///
/// Право писать — у каталога нового имени; сам файл должен быть виден
/// (поиск по пути до него). Разные точки монтирования —
/// [`VfsError::Unsupported`] (вызывающий отличает это заранее через
/// [`same_mount`] и отвечает `EXDEV`).
pub fn link_as(cred: Credentials, old: &str, new: &str) -> Option<VfsResult<()>> {
    let (new_parent, _) = match split_parent(new) {
        Ok(pair) => pair,
        Err(err) => return Some(Err(err)),
    };
    match resolve_as(cred, old, Access::NONE)? {
        Ok(node) if node.metadata().kind == NodeKind::Directory => return Some(Err(VfsError::WrongKind)),
        Ok(_) => {}
        Err(err) => return Some(Err(err)),
    }
    if let Err(err) = resolve_as(cred, new_parent, Access::WRITE)? {
        return Some(Err(err));
    }
    let (Some((source, strip)), Some((target, other))) = (for_path(old), for_path(new)) else {
        return None;
    };
    if !Arc::ptr_eq(&source, &target) || strip != other {
        return Some(Err(VfsError::Unsupported));
    }
    let linked = source.link(inside(strip, old), inside(strip, new));
    if linked.is_ok() {
        notify::emit(new, notify::CREATE);
    }
    Some(linked)
}

/// Перечислить каталог корневой ФС.
///
/// Внешний `None` означает «ничего не смонтировано» — это не ошибка пути, и
/// сообщение о ней должно быть другим.
pub fn list(path: &str) -> Option<VfsResult<Vec<DirEntry>>> {
    with_fs(path, |fs, inner| {
        let node = fs.resolve(inner)?;
        node.list()
    })
}

/// Проверить корневую ФС, ничего не меняя.
///
/// Внешний `None` — «ничего не смонтировано», внутренний — «эта файловая
/// система себя проверять не умеет». Разные ответы на разные вопросы, и
/// сливать их в один было бы враньём: в первом случае корня нет вовсе, во
/// втором он есть и с ним всё в порядке настолько, насколько это вообще можно
/// узнать.
pub fn check_root() -> Option<Option<VfsResult<crate::vfs::CheckSummary>>> {
    with_root(|fs| fs.check())
}

/// Проверить **каждый** смонтированный том.
///
/// Существует потому, что с фазы 32 корень смонтирован только на чтение, а всё,
/// что пишется, живёт на разделе состояния. Проверка, которая смотрит только на
/// корень, с этого момента проверяет ровно тот том, с которым ничего не может
/// случиться, — то есть не проверяет ничего.
pub fn check_all() -> Vec<(&'static str, Option<VfsResult<crate::vfs::CheckSummary>>)> {
    // Список берётся под локом и тут же отпускается: сама проверка читает диск
    // целиком, и держать таблицу монтирования всё это время нельзя.
    let taken = distinct(true);

    let mut results = Vec::new();
    if results.try_reserve_exact(taken.len()).is_err() {
        return Vec::new();
    }
    for (prefix, fs) in taken {
        results.push((prefix, fs.check()));
    }
    results
}

/// Смонтированные тома **по одному разу каждый**.
///
/// Раздел состояния обслуживает пять веток одним объектом, и обход таблицы
/// монтирования подряд проверял бы его пять раз. Это не расточительство, а
/// неверный ответ: пятикратный `fsck` одного тома напечатал бы одни и те же
/// находки пять раз, а пятикратная пометка «закрыт чисто» — пять записей в
/// суперблок вместо одной.
///
/// `deep_first` = `true` отдаёт ветки раньше корня (так проверяют и сбрасывают),
/// `false` — наоборот (так печатают человеку).
fn distinct(deep_first: bool) -> Vec<(&'static str, Arc<dyn FileSystem>)> {
    let mounts = MOUNTS.lock();
    let mut out: Vec<(&'static str, Arc<dyn FileSystem>)> = Vec::new();
    if out.try_reserve(mounts.len()).is_err() {
        return Vec::new();
    }
    for mount in mounts.iter() {
        let name = if mount.prefix.is_empty() { "/" } else { mount.prefix };
        // Сравнение по указателю, а не по имени ФС: два разных тома ext2 — это
        // два разных `Arc`, а один том, смонтированный пять раз, — один и тот
        // же.
        if let Some(seen) = out.iter_mut().find(|(_, fs)| Arc::ptr_eq(fs, &mount.fs)) {
            // Том называется по самой короткой из своих точек монтирования:
            // раздел состояния виден в пяти местах, и звать его «/home» только
            // потому, что это имя длиннее прочих, — значит выбрать наугад.
            if name.len() < seen.0.len() {
                seen.0 = name;
            }
            continue;
        }
        out.push((name, Arc::clone(&mount.fs)));
    }
    if !deep_first {
        out.reverse();
    }
    out
}

/// Сбросить корневую ФС на носитель.
///
/// `None` означает «ничего не смонтировано» — это не отказ, а обычное
/// состояние живого ISO, и путать его с ошибкой нельзя.
pub fn sync_root() -> Option<VfsResult<()>> {
    with_root(|fs| fs.sync())
}

/// Довести отложенные записи всех томов до носителей (том остаётся открытым).
pub fn writeback_all() {
    for (_, fs) in distinct(true) {
        let _ = fs.writeback();
    }
}

/// `fsync`/`fdatasync` программы: [`FileSystem::fsync`] всех томов.
pub fn fsync_all() {
    for (_, fs) in distinct(true) {
        let _ = fs.fsync();
    }
}

/// `sync` всей системы (18.12): [`FileSystem::flush_now`] всех томов - к
/// возврату всё сделанное на носителе, тома остаются открытыми.
pub fn flush_all() {
    for (_, fs) in distinct(true) {
        let _ = fs.flush_now();
    }
}

/// Служебная задача: раз в 5 секунд сбрасывает отложенные записи.
pub fn writeback_task() {
    loop {
        crate::sched::sleep_ms(5_000);
        writeback_all();
    }
}

/// Сбросить **все** смонтированные тома и пометить их чистыми.
///
/// Вызывается перед выключением. Сбрасывать один корень с фазы 32 недостаточно
/// и даже вредно: раздел состояния — единственный, куда система вообще пишет, и
/// оставить его несброшенным значило бы, что каждое выключение требует `fsck`
/// ровно того тома, где лежат данные человека.
///
/// Возвращает первый отказ вместе с точкой монтирования: тот, кто гасит машину,
/// обязан о нём сказать, а не проглотить.
pub fn sync_all() -> Vec<(&'static str, VfsResult<()>)> {
    // Ветки сбрасываются раньше корня: на корне их точки монтирования, и
    // порядок «сначала то, что глубже» — тот же, в каком размонтируют том
    // руками.
    let taken = distinct(true);

    let mut results = Vec::new();
    if results.try_reserve_exact(taken.len()).is_err() {
        return Vec::new();
    }
    for (prefix, fs) in taken {
        results.push((prefix, fs.sync()));
    }
    results
}

/// Прочитать не более `limit` байт файла. Возвращает прочитанное и полный размер
/// файла — чтобы вызывающий мог сказать, что показал не всё.
pub fn read(path: &str, limit: usize) -> Option<VfsResult<(Vec<u8>, u64)>> {
    with_fs(path, |fs, inner| {
        let node = fs.resolve(inner)?;
        let meta = node.metadata();
        if meta.kind != NodeKind::File {
            return Err(VfsError::WrongKind);
        }
        let want = (meta.size as usize).min(limit);
        let mut buf = Vec::new();
        // `try_reserve`, а не `vec![]`: размер приходит из файловой системы, то
        // есть снаружи, и отказ аллокатора обязан стать ошибкой, а не паникой.
        buf.try_reserve_exact(want).map_err(|_| VfsError::OutOfMemory)?;
        buf.resize(want, 0);
        let read = node.read_at(0, &mut buf)?;
        buf.truncate(read);
        Ok((buf, meta.size))
    })
}
