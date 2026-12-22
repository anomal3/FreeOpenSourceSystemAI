//! Корневая ФС ext2 за интерфейсом [`crate::vfs`].
//!
//! Разбор формата здесь не повторяется: он весь в крейте `ext2`, том же самом,
//! которым установщик этот том создавал. Здесь только переходник — из типов
//! крейта в типы VFS и обратно.
//!
//! # Почему замок
//!
//! Трейты VFS отдают узлы по `&self`: файл можно читать, ничего не изменяя.
//! Диск устроен иначе — у него одна очередь запросов, и обращение к ней меняет
//! её состояние. Замок и есть то место, где эти два взгляда сходятся, и он же
//! ровно то, что понадобилось бы настоящему драйверу в любом случае: два
//! одновременных запроса в одну очередь не отправить.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::block::Counted;
use crate::block::cache::Cached;

/// Носитель тома: кеш блоков (фаза 68d) поверх счётчика обращений — счётчик
/// под кешем, и считает он то, что дошло до устройства.
type Disk = Cached<Lane>;

/// Устройство тома под своим замком (фаза 74): кэш блоков ходит к нему под
/// замком тома, а чтение данных файла — мимо замка тома
/// ([`Ext2Node::read_at`]), чтобы `stat` и `open` соседей не ждали диска.
/// Порядок замков прежний: том, потом устройство.
///
/// Чтения — мимо замка, если носитель это умеет ([`disk::ParallelRead`],
/// 31.10.2026): несколько потоков дочитывают свои страницы с диска сразу.
#[derive(Clone)]
pub(super) struct Lane(Arc<Mutex<Counted>>, Option<Arc<dyn disk::ParallelRead>>);

impl Lane {
    pub(super) fn new(device: alloc::boxed::Box<dyn disk::BlockDevice + Send>) -> Self {
        let parallel = device.parallel();
        Self(Arc::new(Mutex::new(Counted::new(device))), parallel)
    }

    pub(super) fn requests(&self) -> u64 {
        self.0.lock().requests()
    }
}

impl disk::BlockDevice for Lane {
    fn sector_size(&self) -> u32 {
        self.0.lock().sector_size()
    }

    fn sector_count(&self) -> u64 {
        self.0.lock().sector_count()
    }

    fn is_read_only(&self) -> bool {
        self.0.lock().is_read_only()
    }

    fn read(&mut self, lba: u64, buf: &mut [u8]) -> disk::Result<()> {
        match &self.1 {
            Some(parallel) => parallel.read_parallel(lba, buf),
            None => self.0.lock().read(lba, buf),
        }
    }

    fn write(&mut self, lba: u64, buf: &[u8]) -> disk::Result<()> {
        self.0.lock().write(lba, buf)
    }

    fn flush(&mut self) -> disk::Result<()> {
        self.0.lock().flush()
    }
}
use disk::BlockDevice as _;
use crate::sync::Mutex;
use crate::vfs::{DirEntry, FileSystem, Metadata, Node, NodeKind, VfsError, VfsResult};

/// Диск вместе с разобранной на нём файловой системой.
///
/// Читатель и редактор держатся оба и намеренно: они смотрят на один том с
/// разных сторон и ничего друг у друга не кэшируют. Читатель помнит только
/// расположение таблиц inode, которое не меняется никогда; редактор — счётчики
/// свободного, которые меняет он сам. Общей изменяемой памяти у них нет, а
/// значит нет и вопроса, кто чью копию не обновил.
struct Inner {
    /// Носитель — любой, лишь бы умел сектора.
    ///
    /// До Phase 26a здесь стоял `VirtioBlk`, и это было не упрощение, а
    /// ограничение: том, лежащий на диске SATA, смонтировать было нечем, потому
    /// что тип не совпадал. Крейт `ext2` всегда работал через
    /// `&mut dyn BlockDevice` — расходилось с ним только ядро.
    disk: Disk,
    fs: ext2::Ext2,
    /// Редактор — только у тома, смонтированного на запись.
    ///
    /// `None` — это не «редактор пока не создан», а «его не будет»: том открыт
    /// только на чтение, и записать в него нельзя даже по ошибке, потому что
    /// писать нечем. Флаг `read_only` рядом с редактором позволял бы забыть
    /// проверку в одном из путей записи; отсутствующий редактор — не позволяет.
    editor: Option<ext2::Editor>,
    /// Том помечен чистым (`sync`): первая правка обязана сперва сбросить
    /// признак «используется» на носитель, и только потом менять данные.
    marked_clean: bool,
}

/// Смонтированный том.
pub struct Ext2Fs {
    inner: Mutex<Inner>,
    /// Кэш имён и inode (фаза 74): `stat` и `open` уже виденного не берут
    /// замок тома. Заполняется и чистится только под замком тома (`inner`),
    /// поэтому устаревшее в него не попадает: правка и её отметка в кэше —
    /// одно действие под одним замком.
    meta: crate::sync::SpinLock<Meta>,
    /// То же устройство, что под кэшем в `inner`, — для чтения мимо замка тома.
    lane: Lane,
    /// Метка тома из суперблока (21.11): по ней «Файлы» отличают тома в
    /// памяти (`scratch-tmp`, `live-opt`) от дисков.
    label: Option<String>,
}

/// Сколько имён и inode помнить, прежде чем начать заново.
const META_LIMIT: usize = 20_000;

#[derive(Default)]
struct Meta {
    /// Каталог → имя → inode; `None` — имени нет (отрицательный ответ: слой
    /// Linux ищет каждый путь сперва внутри корня Debian).
    names: BTreeMap<u32, BTreeMap<String, Option<u32>>>,
    inodes: BTreeMap<u32, ext2::Inode>,
    count: usize,
}

/// Что правка тома сделала устаревшим в кэше имён.
enum Touched<'a> {
    Inode(u32),
    Entry(u32, &'a str),
    All,
}

impl Meta {
    fn forget(&mut self, touched: &[Touched<'_>]) {
        for item in touched {
            match item {
                Touched::Inode(number) => {
                    self.inodes.remove(number);
                }
                Touched::Entry(dir, name) => {
                    if let Some(names) = self.names.get_mut(dir) {
                        names.remove(*name);
                    }
                }
                Touched::All => {
                    *self = Self::default();
                }
            }
        }
    }

    fn room(&mut self) {
        self.count += 1;
        // Куча ядра одна на всё (64 МиБ): кэш имён уступает её первым.
        if self.count > META_LIMIT || (self.count % 256 == 0 && !crate::block::cache::heap_roomy()) {
            *self = Self::default();
        }
    }

    fn keep_inode(&mut self, inode: &ext2::Inode) {
        self.room();
        self.inodes.insert(inode.number, inode.clone());
    }

    fn keep_name(&mut self, dir: u32, name: &str, number: Option<u32>) {
        self.room();
        self.names.entry(dir).or_default().insert(String::from(name), number);
    }
}

/// То, что отдаётся в [`crate::fs::set_root`].
///
/// Отдельная обёртка вокруг `Arc`, потому что узлы обязаны держать ссылку на
/// том: [`Node::lookup`] возвращает новый узел, а тому нужен доступ к диску.
pub struct Ext2Mount(Arc<Ext2Fs>);

/// Перевести ошибку крейта в ошибку VFS.
///
/// Отображение не механическое: `Corrupt` и `Unsupported` означают разное для
/// того, кто увидит сообщение. Первое — испорченный носитель, второе — том,
/// созданный не нами.
fn convert(err: ext2::Error) -> VfsError {
    match err {
        ext2::Error::Io => VfsError::Io,
        ext2::Error::Corrupt => VfsError::Corrupt,
        ext2::Error::NotFound => VfsError::NotFound,
        ext2::Error::NotADirectory => VfsError::WrongKind,
        ext2::Error::BadName => VfsError::BadPath,
        ext2::Error::NoMemory => VfsError::OutOfMemory,
        ext2::Error::Unsupported => VfsError::Unsupported,
        ext2::Error::Exists => VfsError::Exists,
        ext2::Error::NotEmpty => VfsError::NotEmpty,
        ext2::Error::IsADirectory => VfsError::WrongKind,
        ext2::Error::NoSpace | ext2::Error::NoInodes => VfsError::NoSpace,
        _ => VfsError::Corrupt,
    }
}

/// Разбить путь на каталог и последнее имя.
///
/// Свой, а не общий с [`crate::fs`]: там он частный и разбирает путь для узла, а
/// здесь нужен ровно тот же ответ, но внутри реализации файловой системы.
/// Вынести один на двоих значило бы сделать частное решение общим интерфейсом.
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

fn kind_of(kind: ext2::FileType) -> NodeKind {
    match kind {
        ext2::FileType::Directory => NodeKind::Directory,
        // Всё, что не каталог, показывается файлом. Символических ссылок и
        // устройств ext2 у нас не создаёт, а притворяться, что мы умеем их
        // различать, значило бы обещать чтение, которого нет.
        _ => NodeKind::File,
    }
}

fn metadata_of(inode: &ext2::Inode) -> Metadata {
    Metadata {
        kind: kind_of(inode.kind),
        size: inode.size,
        mode: inode.mode,
        uid: inode.uid,
        gid: inode.gid,
        mtime: inode.mtime,
    }
}

impl Ext2Fs {
    /// Смонтировать том, начинающийся с сектора `first_lba`.
    pub fn mount(
        device: alloc::boxed::Box<dyn disk::BlockDevice + Send>,
        first_lba: u64,
        writable: bool,
    ) -> VfsResult<Ext2Mount> {
        let lane = Lane::new(device);
        let mut disk = Cached::deferred(lane.clone());
        let fs = ext2::Ext2::mount(&mut disk, first_lba).map_err(convert)?;
        let label = ext2::Ext2::label(&mut disk, first_lba).ok().filter(|label| !label.is_empty());
        // На томе только для чтения редактор не открывается вовсе — и не
        // только потому, что писать не собираемся: само открытие помечает том
        // используемым, то есть **пишет** в суперблок. Безопасный режим,
        // трогающий том, которого он обещал не трогать, был бы издевательством
        // над словом «безопасный».
        let editor = if writable {
            let editor = ext2::Editor::open(&mut disk, first_lba).map_err(convert)?;
            // Признак «используется» — на носитель сразу, до любой правки.
            disk.flush().map_err(|_| VfsError::Io)?;
            Some(editor)
        } else {
            None
        };
        Ok(Ext2Mount(Arc::new(Self {
            inner: Mutex::new(Inner { disk, fs, editor, marked_clean: false }),
            meta: crate::sync::SpinLock::new(Meta::default()),
            lane,
            label,
        })))
    }

    /// Выполнить изменение тома и записать счётчики.
    ///
    /// Сброс после **каждой** операции, а не по закрытию файла: счётчики
    /// свободного живут в памяти редактора, и уйди машина в перезагрузку до
    /// сброса — новый редактор прочитал бы с диска устаревшие числа и выдал бы
    /// под новый файл блок, уже занятый старым. Не потеря счётчиков, а потеря
    /// данных. Цена — с десяток записей блоков на операцию, и это ровно то
    /// место, где такую цену стоит платить не глядя.
    #[track_caller]
    fn change<R>(
        &self,
        touched: &[Touched<'_>],
        action: impl FnOnce(&mut Disk, &mut ext2::Editor) -> VfsResult<R>,
    ) -> VfsResult<R> {
        let mut guard = self.inner.lock();
        // Штамп времени обновляется перед **каждой** правкой, а не один раз при
        // монтировании. [`ext2::Editor::open`] берёт его из суперблока — из
        // времени последней записи тома, то есть из момента установки, — и до
        // этой фазы все созданные системой файлы получали именно его: одну и ту
        // же дату, не двигавшуюся месяцами. Часы у системы теперь есть, и
        // спросить их дешевле, чем объяснять потом, почему файл создан раньше,
        // чем машина включилась.
        // Тому только для чтения редактора нет вовсе, и запись отказывает
        // здесь — до того, как что-нибудь на диске изменится.
        let Inner { disk, editor, marked_clean, .. } = &mut *guard;
        let Some(editor) = editor.as_mut() else {
            return Err(VfsError::ReadOnly);
        };
        editor.set_time(crate::time::now_unix_u32());
        // Признак «том используется» ставится **до** правки. Обычно он уже
        // стоит с самого монтирования и это ничего не стоит; смысл в другом
        // случае — если том успели пометить чистым (`sync` перед выключением),
        // а потом система продолжила работать, признак надо вернуть, и вернуть
        // до того, как на диске что-то изменится.
        editor.mark_dirty(disk).map_err(convert)?;
        if core::mem::take(marked_clean) {
            disk.flush().map_err(|_| VfsError::Io)?;
        }
        let result = action(disk, editor);
        // Кэш имён чистится и при отказе: правка могла успеть наполовину.
        self.meta.lock().forget(touched);
        let result = result?;
        editor.flush(disk).map_err(convert)?;
        Ok(result)
    }

    /// Inode по номеру: из кэша имён, иначе с тома (под замком тома).
    #[track_caller]
    fn inode(&self, number: u32) -> VfsResult<ext2::Inode> {
        if let Some(inode) = self.meta.lock().inodes.get(&number) {
            return Ok(inode.clone());
        }
        let mut guard = self.inner.lock();
        let Inner { disk, fs, .. } = &mut *guard;
        let inode = fs.inode(disk, number).map_err(convert)?;
        self.meta.lock().keep_inode(&inode);
        Ok(inode)
    }

    fn root_inode(&self) -> VfsResult<ext2::Inode> {
        let mut guard = self.inner.lock();
        let Inner { disk, fs, .. } = &mut *guard;
        fs.root(disk).map_err(convert)
    }

    /// Номер inode каталога по абсолютному пути.
    ///
    /// Нужен переименованию, и только ему: остальные операции работают с узлом,
    /// который у них уже есть, а этой нужны **два** каталога сразу — и нужны
    /// именно номерами, потому что крейт `ext2` адресует каталоги ими.
    fn directory_number(&self, path: &str) -> VfsResult<u32> {
        let mut guard = self.inner.lock();
        let Inner { disk, fs, .. } = &mut *guard;
        let inode = fs.resolve(disk, path).map_err(convert)?;
        if inode.kind != ext2::FileType::Directory {
            return Err(VfsError::WrongKind);
        }
        Ok(inode.number)
    }
}

/// Один и тот же том, смонтированный в нескольких точках.
///
/// Клонируется **ссылка**, а не файловая система: раздел состояния обслуживает
/// сразу `/etc`, `/home`, `/var` и `/opt`, и четыре независимых объекта поверх
/// одного диска означали бы четыре редактора со своими счётчиками свободного —
/// то есть четыре разных мнения о том, какие блоки заняты.
impl Clone for Ext2Mount {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl Ext2Mount {
    /// Геометрия тома и число обращений к диску — строка диагностики при
    /// монтировании. Счётчик запросов здесь не для красоты: он единственное
    /// доказательство, что чтение действительно дошло до устройства, а не было
    /// обслужено чем-то по дороге.
    #[must_use]
    pub fn stats(&self) -> (u32, u32, u32, u64) {
        let guard = self.0.inner.lock();
        let geometry = guard.fs.geometry();
        (
            geometry.blocks,
            geometry.block_size.bytes(),
            geometry.groups,
            guard.disk.inner().requests(),
        )
    }

    /// Закрыли ли том чисто в прошлый раз.
    ///
    /// Спрашивается сразу после монтирования и только там: к этому моменту
    /// редактор уже пометил том используемым, и на диске лежит ответ про
    /// текущий сеанс, а не про прошлый.
    #[must_use]
    pub fn was_clean(&self) -> bool {
        self.0.inner.lock().fs.was_clean()
    }

    /// То же, но словами общего интерфейса — для оболочки.
    fn summary(&self) -> VfsResult<crate::vfs::CheckSummary> {
        let report = self.scan()?;
        let mut problems = Vec::new();
        problems
            .try_reserve_exact(report.problems.len())
            .map_err(|_| VfsError::OutOfMemory)?;
        for problem in &report.problems {
            let mut text = alloc::string::String::new();
            // Строка собирается здесь, а не в крейте `ext2`: там нет ни
            // аллокатора по умолчанию, ни причины знать, кому это показывают.
            core::fmt::Write::write_fmt(&mut text, format_args!("{problem}"))
                .map_err(|_| VfsError::OutOfMemory)?;
            problems.push(text);
        }
        Ok(crate::vfs::CheckSummary {
            problems,
            dropped: report.dropped,
            needs_attention: report.needs_attention(),
            inodes_used: report.inodes_used,
            blocks_used: report.blocks_used,
        })
    }

    /// Проверить смонтированный том, ничего не меняя.
    ///
    /// Только чтение, и это не осторожность, а необходимость: счётчики
    /// свободного живут в памяти редактора, и починка под ним оставила бы его с
    /// устаревшими числами — он выдал бы под новый файл только что
    /// освобождённый блок. Чинит система при монтировании, до того как редактор
    /// появился на свет.
    ///
    /// Замок держится всю проверку: без него другая задача успела бы записать
    /// файл посреди обхода, и «находка» описывала бы не том, а гонку.
    pub fn scan(&self) -> VfsResult<ext2::Report> {
        let mut guard = self.0.inner.lock();
        let first_lba = guard.fs.geometry().first_lba;
        let Inner { disk, .. } = &mut *guard;
        ext2::check(disk, first_lba, ext2::Fix::Nothing).map_err(convert)
    }
}

impl FileSystem for Ext2Mount {
    fn name(&self) -> &'static str {
        "ext2"
    }

    fn label(&self) -> Option<String> {
        self.0.label.clone()
    }

    fn busy(&self) -> bool {
        self.0.inner.is_locked()
    }

    fn root(&self) -> VfsResult<Box<dyn Node>> {
        let inode = self.0.root_inode()?;
        Ok(Box::new(Ext2Node { fs: Arc::clone(&self.0), inode }))
    }

    /// Сбросить счётчики, довести записи до носителя и закрыть том чисто.
    ///
    /// `flush` устройства здесь не менее важен, чем сброс счётчиков: у диска
    /// SATA есть кеш записи, и «записано» без него означает «лежит в
    /// микросхеме диска», что переживает не всякое выключение питания.
    ///
    /// Порядок трёх действий — не стиль. Признак «закрыт чисто» ставится
    /// последним, потому что он утверждает, что предыдущие два состоялись;
    /// поставленный раньше, он обещал бы следующей загрузке то, чего на диске
    /// ещё нет.
    fn check(&self) -> Option<VfsResult<crate::vfs::CheckSummary>> {
        Some(self.summary())
    }

    fn space(&self) -> Option<(u64, u64)> {
        let guard = self.0.inner.lock();
        let editor = guard.editor.as_ref()?;
        let geometry = editor.geometry();
        let total = u64::from(geometry.blocks) * u64::from(geometry.block_size.bytes());
        Some((total, editor.free_bytes()))
    }

    /// Переименовать: то же содержимое под другим именем.
    ///
    /// Номера каталогов выясняются **до** захвата редактора: разбор пути сам
    /// берёт замок тома, и держать его вложенно нельзя.
    fn rename(&self, old: &str, new: &str) -> VfsResult<()> {
        let (old_parent, old_name) = split_parent(old)?;
        let (new_parent, new_name) = split_parent(new)?;
        let old_dir = self.0.directory_number(old_parent)?;
        let new_dir = self.0.directory_number(new_parent)?;
        // Переименование поверх существующего файла удаляет тот: его
        // страницы в кэше больше не его.
        if let Ok(target) = self.resolve(new) {
            if let Some(key) = target.cache_key() {
                crate::mm::pagecache::forget(key);
            }
        }

        self.0.change(&[Touched::All], |disk, editor| {
            editor
                .rename(disk, old_dir, old_name, new_dir, new_name)
                .map_err(convert)
        })
    }

    /// Жёсткая ссылка (14.12): номера выясняются до захвата редактора, как
    /// у [`Self::rename`].
    fn link(&self, old: &str, new: &str) -> VfsResult<()> {
        let (new_parent, new_name) = split_parent(new)?;
        let new_dir = self.0.directory_number(new_parent)?;
        let number = self.resolve(old)?.file_id().ok_or(VfsError::NotFound)?.1;
        let number = u32::try_from(number).map_err(|_| VfsError::Corrupt)?;
        self.0.change(&[Touched::Entry(new_dir, new_name), Touched::Inode(new_dir), Touched::Inode(number)], |disk, editor| {
            editor.link(disk, number, new_dir, new_name).map_err(convert)
        })
    }

    fn sync(&self) -> VfsResult<()> {
        let mut guard = self.0.inner.lock();
        let Inner { disk, editor, .. } = &mut *guard;
        // Тому, открытому на чтение, сбрасывать нечего: он не менялся и не
        // помечался используемым, а значит и закрывать его не надо.
        let Some(editor) = editor.as_mut() else {
            return Ok(());
        };
        // Закрытие тома — единственное место, где резервные копии
        // суперблока имеет смысл догонять: здесь это стоит полсотни блоков
        // один раз, а не на каждую запись файла.
        editor.flush_everywhere(disk).map_err(convert)?;
        disk.flush().map_err(|_| VfsError::Io)?;
        editor.mark_clean(disk).map_err(convert)?;
        disk.flush().map_err(|_| VfsError::Io)?;
        guard.marked_clean = true;
        Ok(())
    }

    fn retire(&self) -> VfsResult<()> {
        self.sync()?;
        // Редактора больше нет: том только на чтение до размонтирования.
        self.0.inner.lock().editor = None;
        Ok(())
    }

    /// Довести отложенные записи до носителя (без закрытия тома).
    ///
    /// Порциями по 4 МиБ с отпусканием замка между ними: сброс десятков
    /// мегабайт иначе держал бы замок тома, и все `stat`/`open` ждали бы его.
    fn writeback(&self) -> VfsResult<()> {
        const PORTION: usize = 4 * 1024 * 1024;
        loop {
            let mut guard = self.0.inner.lock();
            if !guard.disk.is_dirty() {
                return Ok(());
            }
            let more = guard.disk.write_back_some(PORTION).map_err(|_| VfsError::Io)?;
            if !more {
                return guard.disk.flush().map_err(|_| VfsError::Io);
            }
            drop(guard);
            crate::sched::yield_now();
        }
    }
}

/// Узел тома: файл или каталог.
///
/// `inode` — снимок на момент открытия: из него берутся только номер и вид.
/// Длину, карту блоков и записи каталога каждый вызов читает заново (фаза
/// 71i): узел живёт, пока открыт файл, а запись через него же или через
/// другой дескриптор файл растит — и снимок, по которому читали раньше,
/// отвечал по старой длине и старым блокам. SQLite, читающая назад только что
/// записанную страницу, получала нули и считала базу испорченной.
struct Ext2Node {
    fs: Arc<Ext2Fs>,
    inode: ext2::Inode,
}

impl Node for Ext2Node {
    fn cache_key(&self) -> Option<(usize, u64)> {
        (self.inode.kind == ext2::FileType::Regular).then(|| self.key())
    }

    fn file_id(&self) -> Option<(usize, u64)> {
        Some(self.key())
    }

    fn metadata(&self) -> Metadata {
        match self.fs.inode(self.inode.number) {
            Ok(inode) => metadata_of(&inode),
            Err(_) => metadata_of(&self.inode),
        }
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> VfsResult<usize> {
        if self.inode.kind != ext2::FileType::Regular {
            return Err(VfsError::WrongKind);
        }
        let inode = self.fs.inode(self.inode.number)?;
        if offset >= inode.size {
            return Ok(0);
        }
        let want = buf.len().min(usize::try_from(inode.size - offset).unwrap_or(usize::MAX));
        // Через буфер ядра: под замком тома память программы не трогается.
        // `buf` у `read` — её память, и копирование в неё может отказать
        // страницей; обработчику нужен замок процесса, а его держит, скажем,
        // `munmap` файла `MAP_SHARED`, который сбрасывает страницы и ждёт
        // этот же замок тома — взаимная блокировка (Rider, 29.10).
        let mut bounce = bounce_buffer(want)?;
        let mut done = 0;
        while done < want {
            let at = offset + done as u64;
            // Кусок, чьи блоки целиком помещаются в буфер.
            let within = (at % BLOCK as u64) as usize;
            let take = (want - done).min(bounce.len() - within);
            let got = self.read_piece(&inode, at, take, &mut bounce)?;
            buf[done..done + got].copy_from_slice(&bounce[..got]);
            done += got;
            if got < take {
                break;
            }
        }
        Ok(done)
    }

    fn list(&self) -> VfsResult<Vec<DirEntry>> {
        let mut guard = self.fs.inner.lock();
        let Inner { disk, fs, .. } = &mut *guard;
        let current = fs.inode(disk, self.inode.number).map_err(convert)?;
        let entries = fs.list(disk, &current).map_err(convert)?;

        let mut out = Vec::new();
        out.try_reserve_exact(entries.len())
            .map_err(|_| VfsError::OutOfMemory)?;
        for entry in entries {
            // Ни размера, ни прав запись каталога не хранит — всё это в inode,
            // и его приходится читать на каждое имя. Лишнее обращение к диску
            // на запись заметно на большом каталоге, но перечисление вызывает
            // человек командой `ls`, а не горячий путь.
            let node = fs.inode(disk, entry.inode).map_err(convert)?;
            out.push(DirEntry {
                name: entry.name,
                kind: kind_of(entry.kind),
                size: node.size,
                mode: node.mode,
                uid: node.uid,
                gid: node.gid,
                mtime: node.mtime,
            });
        }
        Ok(out)
    }

    fn lookup(&self, name: &str) -> VfsResult<Box<dyn Node>> {
        let dir = self.inode.number;
        let known = self.fs.meta.lock().names.get(&dir).and_then(|names| names.get(name).copied());
        let inode = match known {
            Some(None) => return Err(VfsError::NotFound),
            Some(Some(number)) => self.fs.inode(number)?,
            None => {
                let current = self.fs.inode(dir)?;
                let mut guard = self.fs.inner.lock();
                let Inner { disk, fs, .. } = &mut *guard;
                let entry = fs.lookup(disk, &current, name).map_err(convert)?;
                let Some(entry) = entry else {
                    self.fs.meta.lock().keep_name(dir, name, None);
                    return Err(VfsError::NotFound);
                };
                let inode = fs.inode(disk, entry.inode).map_err(convert)?;
                let mut meta = self.fs.meta.lock();
                meta.keep_name(dir, name, Some(inode.number));
                meta.keep_inode(&inode);
                inode
            }
        };
        Ok(Box::new(Ext2Node { fs: Arc::clone(&self.fs), inode }))
    }

    fn write_at(&self, offset: u64, data: &[u8]) -> VfsResult<usize> {
        if self.inode.kind != ext2::FileType::Regular {
            return Err(VfsError::WrongKind);
        }
        crate::mm::pagecache::forget(self.key());
        // Через буфер ядра, по той же причине, что и в `read_at`.
        let mut bounce = bounce_buffer(data.len())?;
        let mut done = 0;
        while done < data.len() {
            let take = (data.len() - done).min(bounce.len());
            bounce[..take].copy_from_slice(&data[done..done + take]);
            let piece = &bounce[..take];
            let at = offset + done as u64;
            let wrote = self.fs.change(&[Touched::Inode(self.inode.number)], |disk, editor| {
                editor.write_at(disk, self.inode.number, at, piece).map_err(convert)
            })?;
            done += wrote;
            if wrote < take {
                break;
            }
        }
        Ok(done)
    }

    fn truncate(&self, size: u64) -> VfsResult<()> {
        if self.inode.kind != ext2::FileType::Regular {
            return Err(VfsError::WrongKind);
        }
        crate::mm::pagecache::forget(self.key());
        self.fs.change(&[Touched::Inode(self.inode.number)], |disk, editor| {
            editor
                .truncate(disk, self.inode.number, size)
                .map_err(convert)
        })
    }

    fn chmod(&self, mode: u16) -> VfsResult<()> {
        let number = self.inode.number;
        self.fs.change(&[Touched::Inode(number)], |disk, editor| editor.set_mode(disk, number, mode).map_err(convert))
    }

    fn chown(&self, uid: u32, gid: u32) -> VfsResult<()> {
        let number = self.inode.number;
        self.fs.change(&[Touched::Inode(number)], |disk, editor| editor.set_owner(disk, number, uid, gid).map_err(convert))
    }

    fn times(&self) -> crate::vfs::Times {
        let inode = self.fs.inode(self.inode.number).unwrap_or_else(|_| self.inode.clone());
        crate::vfs::Times { mtime: inode.mtime, atime: inode.atime, ctime: inode.ctime }
    }

    fn set_times(&self, atime: Option<u32>, mtime: Option<u32>) -> VfsResult<()> {
        let number = self.inode.number;
        self.fs.change(&[Touched::Inode(number)], |disk, editor| {
            editor.set_times(disk, number, atime, mtime).map_err(convert)
        })
    }

    fn create(&self, name: &str, mode: u16, uid: u32, gid: u32) -> VfsResult<Box<dyn Node>> {
        let dir = self.inode.number;
        let number = self.fs.change(&[Touched::Entry(dir, name), Touched::Inode(dir)], |disk, editor| {
            editor
                .create(disk, self.inode.number, name, mode, uid, gid)
                .map_err(convert)
        })?;
        self.child(number)
    }

    fn mkdir(&self, name: &str, mode: u16, uid: u32, gid: u32) -> VfsResult<Box<dyn Node>> {
        let dir = self.inode.number;
        let number = self.fs.change(&[Touched::Entry(dir, name), Touched::Inode(dir)], |disk, editor| {
            editor
                .mkdir(disk, self.inode.number, name, mode, uid, gid)
                .map_err(convert)
        })?;
        self.child(number)
    }

    fn unlink(&self, name: &str) -> VfsResult<()> {
        // Номер inode уйдёт под новый файл — его страницы в кэше больше не
        // этого файла.
        let mut child_number = None;
        if let Ok(child) = self.lookup(name) {
            if let Some(key) = child.cache_key() {
                crate::mm::pagecache::forget(key);
                child_number = u32::try_from(key.1).ok();
            }
        }
        let dir = self.inode.number;
        // Номер ребёнка неизвестен (каталог, не нашёлся) — забыть всё.
        let child = child_number.map_or(Touched::All, Touched::Inode);
        self.fs.change(&[Touched::Entry(dir, name), Touched::Inode(dir), child], |disk, editor| {
            editor
                .unlink(disk, self.inode.number, name)
                .map_err(convert)
        })
    }

    fn rmdir(&self, name: &str) -> VfsResult<()> {
        self.fs.change(&[Touched::All], |disk, editor| {
            editor
                .rmdir(disk, self.inode.number, name)
                .map_err(convert)
        })
    }
}

/// Длина буфера ядра для чтения и записи через него.
pub(super) const BOUNCE: usize = 256 * 1024;

/// Запас буферов: выделять 256 КиБ из кучи на каждый `read` значило рвать
/// её на куски (фаза 74 — Rider в VirtualBox упирался в аллокатор).
static BOUNCES: crate::sync::SpinLock<Vec<Vec<u8>>> = crate::sync::SpinLock::new(Vec::new());

/// Буфер ядра из запаса; уходя, возвращается в запас. Общий с btrfs.
pub(super) struct Bounce(Vec<u8>);

impl core::ops::Deref for Bounce {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl core::ops::DerefMut for Bounce {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl Drop for Bounce {
    fn drop(&mut self) {
        let buffer = core::mem::take(&mut self.0);
        let mut pool = BOUNCES.lock();
        if pool.len() < 16 && pool.try_reserve(1).is_ok() {
            pool.push(buffer);
        }
    }
}

/// Буфер ядра для чтения и записи через него: всегда [`BOUNCE`] байт.
pub(super) fn bounce_buffer(_len: usize) -> VfsResult<Bounce> {
    if let Some(buffer) = BOUNCES.lock().pop() {
        return Ok(Bounce(buffer));
    }
    let mut bounce = Vec::new();
    bounce.try_reserve_exact(BOUNCE).map_err(|_| VfsError::OutOfMemory)?;
    bounce.resize(BOUNCE, 0);
    Ok(Bounce(bounce))
}

/// Блок тома, который читается мимо замка (у других — только под замком).
const BLOCK: usize = 4096;

impl Ext2Node {
    /// Прочитать `take` байт файла с `at` в начало `bounce`; `at % BLOCK +
    /// take` не больше длины `bounce`.
    ///
    /// Фаза 74: ожидание диска — вне замка тома. Под замком — только
    /// отображение блоков (таблицы косвенности почти всегда в кэше) и то,
    /// что уже лежит в кэше блоков; пропуски читаются с устройства без замка
    /// тома, и прочитанное ложится в кэш, только если в эти секторы за это
    /// время никто не писал. Писали — кусок перечитывается обычным путём под
    /// замком: данные чтения, начатого до записи, ещё годны, а кэшу нужна
    /// верность навсегда.
    fn read_piece(&self, inode: &ext2::Inode, at: u64, take: usize, bounce: &mut [u8]) -> VfsResult<usize> {
        let locked = |guard: &mut Inner, bounce: &mut [u8]| {
            let Inner { disk, fs, .. } = guard;
            fs.read_at(disk, inode, at, &mut bounce[..take]).map_err(convert)
        };
        let within = (at % BLOCK as u64) as usize;
        let count = (within + take).div_ceil(BLOCK);
        let first = u32::try_from(at / BLOCK as u64).map_err(|_| VfsError::Unsupported)?;
        // Отрезки пропусков: (первый блок куска, блоков, сектор).
        let mut runs: Vec<(usize, usize, u64)> = Vec::new();
        let since = {
            let mut guard = self.fs.inner.lock();
            if guard.fs.geometry().block_size.bytes() as usize != BLOCK || count * BLOCK > bounce.len() {
                return locked(&mut guard, bounce);
            }
            let Inner { disk, fs, .. } = &mut *guard;
            let mut map = [0u32; BOUNCE / BLOCK];
            fs.blocks(disk, inode, first, &mut map[..count]).map_err(convert)?;
            let geometry = fs.geometry();
            for k in 0..count {
                let slice = &mut bounce[k * BLOCK..(k + 1) * BLOCK];
                if map[k] == 0 {
                    slice.fill(0);
                    continue;
                }
                let lba = geometry.block_lba(map[k]);
                if disk.peek(lba, slice) {
                    continue;
                }
                match runs.last_mut() {
                    Some((start, len, _)) if *start + *len == k && map[k] == map[*start] + *len as u32 => *len += 1,
                    _ => {
                        if runs.try_reserve(1).is_err() {
                            return locked(&mut guard, bounce);
                        }
                        runs.push((k, 1, lba));
                    }
                }
            }
            if runs.is_empty() {
                bounce.copy_within(within..within + take, 0);
                return Ok(take);
            }
            if runs.iter().any(|&(_, len, lba)| !disk.clean_on_media(lba, len * BLOCK)) {
                return locked(&mut guard, bounce);
            }
            disk.generation()
        };
        let mut lane = self.fs.lane.clone();
        for &(start, len, lba) in &runs {
            lane.read(lba, &mut bounce[start * BLOCK..(start + len) * BLOCK]).map_err(|_| VfsError::Io)?;
        }
        let mut guard = self.fs.inner.lock();
        let sector = u64::from(guard.disk.sector_size().max(1));
        let stale = runs
            .iter()
            .any(|&(_, len, lba)| guard.disk.written_since(since, lba, (len * BLOCK) as u64 / sector));
        if stale {
            return locked(&mut guard, bounce);
        }
        for &(start, len, lba) in &runs {
            guard.disk.adopt(lba, &bounce[start * BLOCK..(start + len) * BLOCK]);
        }
        drop(guard);
        bounce.copy_within(within..within + take, 0);
        Ok(take)
    }

    /// Ключ файла в кэше страниц: том и номер inode.
    fn key(&self) -> (usize, u64) {
        (Arc::as_ptr(&self.fs) as *const () as usize, u64::from(self.inode.number))
    }

    /// Узел по номеру inode — то, что возвращают создающие операции.
    ///
    /// Inode перечитывается с диска, а не собирается из того, что мы только что
    /// записали: так возвращённый узел описывает том, а не наши намерения
    /// насчёт него.
    fn child(&self, number: u32) -> VfsResult<Box<dyn Node>> {
        let inode = self.fs.inode(number)?;
        Ok(Box::new(Ext2Node { fs: Arc::clone(&self.fs), inode }))
    }
}

