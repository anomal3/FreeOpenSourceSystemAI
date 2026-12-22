//! Открытые файлы программы.
//!
//! # Таблица принадлежит программе, а не системе
//!
//! С Phase 13a программ одновременно бывает несколько, и таблица у каждой своя:
//! она живёт в [`super::Program`], то есть в задаче. Общая таблица означала бы,
//! что дескриптор, выданный одной программе, виден другой — доступ, права на
//! который проверялись не для неё.
//!
//! Уничтожается таблица вместе с программой, на всех путях выхода, включая
//! отказ.
//!
//! # Почему предел маленький
//!
//! [`MAX_OPEN_FILES`] — 1024 (до 09.11.2026 — тридцать два, до фазы 65a — восемь). Таблица растёт по мере открытия, а предел записан в договоре с
//! программой: вызов, который иногда отвечает «слишком много открытых файлов»,
//! понятнее вызова, который иногда съедает кучу ядра. Узел ext2 держит `Arc` на
//! том и разобранный inode — сотни байт, но выделяет их куча ядра, а не
//! программа, и предела у неё нет.

use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use alloc::collections::BTreeSet;
use alloc::sync::Arc;
use alloc::vec::Vec;

use user_abi::{FD_FIRST, MAX_OPEN_FILES, O_CREATE, O_TRUNC, O_WRITE};

/// Права, с которыми создаётся файл по [`O_CREATE`].
///
/// Постоянная, а не аргумент вызова: `umask` и режим создания — это уже
/// политика, а её место там, где есть кому её задавать. Читать всем, писать
/// владельцу — то же, что даёт `touch` под обычным `umask` 022.
const DEFAULT_MODE: u16 = 0o644;

use crate::vfs::perm::{Access, Credentials};
use crate::vfs::{DirEntry, Node, NodeKind, VfsError};

use super::pipe::{self, PipeError};

/// Открытый файл: узел, то, докуда программа его дочитала, и можно ли в него
/// писать.
struct Open {
    /// Узел, а не путь: путь может быть переименован под руками, открытый файл
    /// — нет.
    ///
    /// `Arc`, а не `Box`, с фазы 41: отображение файла в память живёт своей
    /// жизнью и обязано пережить закрытие дескриптора. Разделяемое владение
    /// здесь — не удобство, а само обещание `SYS_MMAP_FILE`: программа,
    /// отобразившая файл, закрывает дескриптор сразу же, потому что он ей
    /// больше не нужен, и страницы обязаны продолжать подкачиваться.
    node: Arc<dyn Node>,
    /// Докуда программа дочитала — и **общее** у всех копий дескриптора.
    ///
    /// Атомик, а не обычное число, с фазы 44: `SYS_DUP` выдаёт второй номер на
    /// тот же открытый файл, и позиция у них обязана быть одна. Отдельные
    /// позиции выглядели бы как работающий `dup` ровно до первой дописи в
    /// конец — и это тот род ошибки, который находят не в отладчике, а в
    /// испорченном файле.
    ///
    /// Взаимного исключения этот атомик **не** даёт и не обязан: «прочитать и
    /// сдвинуть» — две операции, и атомарны они не сами по себе, а потому, что
    /// обе идут под локом программы ([`super::with_current`]). Двух задач у
    /// одной таблицы не бывает: дескрипторы не наследуются при запуске (см.
    /// договор `SYS_SPAWN`), так что делить позицию может только сама программа
    /// с собой.
    offset: AtomicU64,
    /// Position lock of this open file (21.11.2026, like Linux `f_pos_lock`):
    /// [`FileIo`] reads and writes outside the process lock, so "take the
    /// position, do the I/O, move it" is made atomic here - two threads (or a
    /// parent and a forked child) reading one descriptor get consecutive
    /// pieces. Only [`FileIo`] takes it, never under the process lock: it
    /// copies to the program's memory while holding it, and a fault there
    /// takes the process lock (order: position, then process).
    pos: crate::sync::Mutex<()>,
    /// Право писать спрошено при открытии и запомнено здесь. Перепроверять его
    /// на каждой записи не нужно и неверно: в Unix смена прав не отбирает уже
    /// открытый файл, и ровно на это рассчитывает всякий, кто держит файл
    /// открытым дольше одной операции.
    writable: bool,
    /// Снимок каталога, если открыт каталог. У файла — `None`.
    ///
    /// Список читается один раз, при открытии, и дальше не обновляется. Это не
    /// экономия, а обещание, записанное в договоре: перечисление, которое
    /// меняется под руками у того, кто его читает, невозможно ни закончить, ни
    /// объяснить — POSIX решает это тем же снимком. Заодно исчезает
    /// квадратичность: иначе каждая запись стоила бы полного перечисления, а
    /// каждое перечисление — чтения inode на каждое имя.
    entries: Option<Vec<DirEntry>>,
    /// `O_APPEND` Linux (фаза 74): каждая запись — в конец файла, какой бы ни
    /// была позиция. Без него журналы, дописываемые от запуска к запуску
    /// (`idea.log` Rider), писались с начала и затирали сами себя.
    append: AtomicBool,
    /// Брал ли этот открытый файл блокировки OFD или `flock` (08.11.2026):
    /// только тогда при его уничтожении есть что снимать в таблице блокировок.
    ofd_locked: AtomicBool,
    /// Путь файла, открытого на запись по имени (20.11): закрытие после
    /// записи — событие `FSN_CLOSE_WRITE` наблюдающим за каталогом
    /// ([`crate::fs::notify`]).
    path: Option<alloc::boxed::Box<str>>,
    /// Писали ли в файл через этот открытый.
    wrote: AtomicBool,
    /// Counted in [`crate::fs::orphan`] (29.11): a file deleted while open
    /// lives until the last open file of it goes.
    held: Option<(usize, u64)>,
}

impl Drop for Open {
    /// Закрыта последняя копия открытого файла — его блокировки OFD и `flock`
    /// уходят вместе с ним.
    fn drop(&mut self) {
        if self.ofd_locked.load(Ordering::Relaxed) {
            crate::fs::locks::release(crate::fs::locks::Owner::Open(self as *const Open as usize));
        }
        if let Some(path) = self.path.as_deref().filter(|_| self.wrote.load(Ordering::Relaxed)) {
            crate::fs::notify::emit(path, crate::fs::notify::MODIFY);
            crate::fs::notify::emit(path, crate::fs::notify::CLOSE_WRITE);
        }
        if let Some(key) = self.held {
            crate::fs::orphan::drop_hold(key);
        }
    }
}

/// Снятый с таблицы дескриптор ([`Table::take`]): закрывается, когда его
/// отпускают.
pub struct Taken(#[allow(dead_code)] Slot);

/// Что лежит в месте таблицы.
///
/// Файл или конец канала — и это единственное место, где они различаются.
/// Дальше по коду дескриптор остаётся числом, а `read` и `write` спрашивают у
/// таблицы, куда именно идти. Иначе программе пришлось бы знать, чем её
/// стандартный ввод оказался сегодня, — а весь смысл канала в том, что не
/// приходится.
enum Slot {
    /// Открытый файл. `Arc`, потому что дескрипторов на него бывает несколько:
    /// `SYS_DUP` кладёт в другое место таблицы ссылку на **тот же** `Open`, и
    /// закрытие одного номера оставляет файл живым, пока цел хоть один.
    File(Arc<Open>),
    /// Читающий конец: из него берёт `read`.
    PipeRead(pipe::Reader, Mode),
    /// Пишущий конец: в него отдаёт `write`.
    PipeWrite(pipe::Writer, Mode),
    /// Сокет (фаза 65a). Читают и пишут его не здесь, а в `sock.rs`, вне
    /// замка программы: сокет ждёт, а таблица под замком ждать не может.
    Socket(Arc<super::sock::Sock>),
    /// Стандартный поток, с которым программа запущена (фаза 71d): терминал
    /// или канал запускающего — то, что раньше стояло за номерами 0, 1 и 2
    /// без всякой таблицы. Местом таблицы он стал у программ Linux: `dup2`
    /// уводит его на другой номер и возвращает обратно, `close(0)`
    /// освобождает ноль. Читают и пишут его не здесь — номер потока узнаёт
    /// [`Table::std_target`], и дальше работает прежний путь.
    Std(u8),
    /// Объект слоя Linux (фаза 71e): сокет `AF_UNIX`, `eventfd`, `timerfd`,
    /// `epoll`. Читает и пишет его сам слой Linux — вне замка программы.
    Object(Arc<dyn Object>, Mode),
}

/// Объект ядра за дескриптором программы Linux (фаза 71e).
///
/// Ошибки — `-errno` Linux: объекты есть только у программ Linux. Ни один
/// метод не ждёт: «пока нечего» — `-EAGAIN`, а ждёт вызывающий, вне замков.
pub trait Object: Send + Sync {
    fn read(&self, buf: &mut [u8]) -> Result<usize, i64>;
    fn write(&self, data: &[u8]) -> Result<usize, i64>;
    /// `(есть что читать, есть куда писать, другая сторона закрыта)`.
    fn readiness(&self) -> (bool, bool, bool);
    /// Тип для `fstat` (`S_IF*`); ноль — «анонимный узел» (`eventfd`).
    fn mode(&self) -> u32;
    /// Когда готовность может смениться сама, по времени (`timerfd`) — в
    /// миллисекундах работы системы.
    fn deadline(&self) -> Option<u64> {
        None
    }
    /// Сколько байт можно прочитать сразу (`FIONREAD`); `None` — объект не
    /// знает, тогда ответ — по готовности.
    fn pending(&self) -> Option<usize> {
        None
    }
    fn as_any(&self) -> &dyn core::any::Any;
}

/// Дескриптор, вынутый для передачи другому процессу (`SCM_RIGHTS`, фаза
/// 71e): ссылка на то же открытое.
pub struct Handle(Slot);

impl Clone for Handle {
    fn clone(&self) -> Self {
        Self(self.0.copy())
    }
}

impl Handle {
    /// Разделяемая память за дескриптором (`memfd`, `/dev/shm`) — так сервер
    /// Wayland в ядре читает буферы `wl_shm` (фаза 71i).
    #[must_use]
    pub fn shared_memory(&self) -> Option<Arc<super::shm::SharedMem>> {
        match &self.0 {
            Slot::File(open) => open.node.shared_memory(),
            _ => None,
        }
    }

    /// Общая память обычного файла за дескриптором (07.11): Wine 11 отдаёт
    /// серверу Wayland буфер окна дескриптором файла своего раздела, а не
    /// `memfd`. Объект — тот же, что у `mmap(MAP_SHARED)` этого файла в
    /// программе ([`super::shm::SharedMem::for_file`]), так что сервер видит
    /// то, что программа рисует.
    #[must_use]
    pub fn file_memory(&self, size: usize) -> Option<Arc<super::shm::SharedMem>> {
        match &self.0 {
            Slot::File(open) => super::shm::SharedMem::for_file(Arc::clone(&open.node), 0, size, false),
            _ => None,
        }
    }

    /// Объект слоя Linux за дескриптором (18.11.2026): dma-buf, пришедший
    /// серверу Wayland через `SCM_RIGHTS` (`zwp_linux_dmabuf_v1`, NVK).
    #[must_use]
    pub fn object(&self) -> Option<&Arc<dyn Object>> {
        match &self.0 {
            Slot::Object(object, _) => Some(object),
            _ => None,
        }
    }

    /// Дескриптор на узел, открытый ядром, — чтобы отдать его программе
    /// (`SCM_RIGHTS`; раскладка клавиатуры Wayland, фаза 71i).
    #[must_use]
    pub fn of_node(node: Arc<dyn Node>, writable: bool) -> Self {
        Self(Slot::File(Arc::new(Open { held: crate::fs::orphan::hold(&*node), node, offset: AtomicU64::new(0), pos: crate::sync::Mutex::new(()), writable, entries: None, append: AtomicBool::new(false), ofd_locked: AtomicBool::new(false), path: None, wrote: AtomicBool::new(false) })))
    }

    /// The write end of a kernel pipe as a descriptor for a program (a
    /// blocking one, like a Linux `pipe`): the Wayland server hands it to the
    /// owner of the selection with `wl_data_source.send` and reads the other
    /// end itself (clipboard bridge, 24.11.2026).
    #[must_use]
    pub fn of_pipe_write(writer: pipe::Writer) -> Self {
        Self(Slot::PipeWrite(writer, Mode::new(false)))
    }

    /// Write into this descriptor from the kernel without waiting (the
    /// Wayland server writing the clipboard to a client's pipe). `Ok(n)` -
    /// written; `Err(true)` - full right now; `Err(false)` - the reader is gone
    /// or the descriptor cannot be written this way.
    pub fn write_now(&self, data: &[u8]) -> Result<usize, bool> {
        match &self.0 {
            Slot::PipeWrite(writer, _) => match writer.write(data, false) {
                Ok(n) => Ok(n),
                Err(pipe::PipeError::WouldBlock) => Err(true),
                Err(_) => Err(false),
            },
            Slot::Object(object, _) => match object.write(data) {
                Ok(n) => Ok(n),
                Err(code) if code == -11 => Err(true),
                Err(_) => Err(false),
            },
            _ => Err(false),
        }
    }
}

/// `read`/`write` of regular files without the process lock (21.11.2026,
/// after hw-log14); `fileio off` - under it, as before (A/B in one boot).
///
/// Every call of a program takes its process lock at least briefly; the old
/// `read` held it for the whole file-system read, so one 2 ms exFAT read
/// from the USB stick stalled all of D2R's threads at their next call.
pub static UNLOCKED_IO: AtomicBool = AtomicBool::new(true);

/// Reads and writes outside the lock go through a kernel buffer of up to this
/// much at a time.
const IO_CHUNK: usize = 64 * 1024;

/// An open regular file taken out of the descriptor table
/// ([`Table::file_io`]) to be read or written without the process lock.
///
/// The file system fills (or drains) a kernel buffer and the program's memory
/// is touched only between file-system calls: a fault on it (a lazy page,
/// copy-on-write) takes the process lock, and must never happen inside a
/// file system's own locks. The position lock ([`Open::pos`]) is held over the
/// whole call.
pub struct FileIo(Arc<Open>);

/// Open `path` into the current program's table: the file system is asked
/// outside the process lock, only the descriptor is installed under it
/// (`fileio off` - all under it, as before). `None` - no program.
pub fn open_in_current(cred: Credentials, path: &str, flags: usize) -> Option<Result<usize, FileError>> {
    if !UNLOCKED_IO.load(Ordering::Relaxed) {
        return super::with_current(|program| program.files.open(cred, path, flags));
    }
    match Table::open_handle(cred, path, flags) {
        Ok(handle) => super::with_current(|program| program.files.install_handle(handle)),
        Err(err) => Some(Err(err)),
    }
}

fn io_buffer(len: usize) -> Result<Vec<u8>, FileError> {
    let size = len.min(IO_CHUNK);
    let mut chunk = Vec::new();
    chunk.try_reserve_exact(size).map_err(|_| FileError::Vfs(VfsError::OutOfMemory))?;
    chunk.resize(size, 0);
    Ok(chunk)
}

impl FileIo {
    /// `read(2)` into the program's memory `[ptr, ptr + len)`: from the
    /// position, which moves by what was read. Zero is the end of the file.
    ///
    /// # Safety
    ///
    /// The range was checked to be the current program's and writable
    /// (`space::user_can(.., WRITE)`), and the caller holds no lock that a
    /// fault on it would take (the process lock in particular).
    pub unsafe fn read_to_user(&self, ptr: usize, len: usize) -> Result<usize, FileError> {
        let open = &*self.0;
        if open.entries.is_some() {
            return Err(FileError::Vfs(VfsError::WrongKind));
        }
        let mut chunk = io_buffer(len)?;
        let _pos = open.pos.lock();
        let start = open.offset.load(Ordering::Relaxed);
        let mut done = 0;
        while done < len {
            let want = (len - done).min(IO_CHUNK);
            let got = match open.node.read_at(start + done as u64, &mut chunk[..want]) {
                Ok(got) => got.min(want),
                Err(err) if done == 0 => return Err(FileError::Vfs(err)),
                Err(_) => break,
            };
            // SAFETY: the function's contract.
            unsafe { core::ptr::copy_nonoverlapping(chunk.as_ptr(), (ptr + done) as *mut u8, got) };
            done += got;
            if got < want {
                break;
            }
        }
        open.offset.store(start + done as u64, Ordering::Relaxed);
        Ok(done)
    }

    /// `write(2)` from the program's memory `[ptr, ptr + len)`: at the
    /// position (or the end with `O_APPEND`), which moves by what was written.
    ///
    /// # Safety
    ///
    /// As [`FileIo::read_to_user`], the range readable.
    pub unsafe fn write_from_user(&self, ptr: usize, len: usize) -> Result<usize, FileError> {
        let open = &*self.0;
        if !open.writable || open.entries.is_some() {
            return Err(FileError::Vfs(VfsError::PermissionDenied));
        }
        let mut chunk = io_buffer(len)?;
        let _pos = open.pos.lock();
        let mut at = if open.append.load(Ordering::Relaxed) {
            open.node.metadata().size
        } else {
            open.offset.load(Ordering::Relaxed)
        };
        let mut done = 0;
        while done < len {
            let want = (len - done).min(IO_CHUNK);
            // SAFETY: the function's contract.
            unsafe { core::ptr::copy_nonoverlapping((ptr + done) as *const u8, chunk.as_mut_ptr(), want) };
            let written = match open.node.write_at(at, &chunk[..want]) {
                Ok(written) => written.min(want),
                Err(err) if done == 0 => return Err(FileError::Vfs(err)),
                Err(_) => break,
            };
            at += written as u64;
            done += written;
            if written < want {
                break;
            }
        }
        open.offset.store(at, Ordering::Relaxed);
        if open.path.is_some() {
            open.wrote.store(true, Ordering::Relaxed);
        }
        Ok(done)
    }
}

impl Slot {
    /// Ещё одна ссылка на то же самое (`dup`, `fork`).
    fn copy(&self) -> Self {
        match self {
            Self::File(open) => Self::File(Arc::clone(open)),
            Self::PipeRead(reader, mode) => Self::PipeRead(reader.clone(), mode.clone()),
            Self::PipeWrite(writer, mode) => Self::PipeWrite(writer.clone(), mode.clone()),
            Self::Socket(socket) => Self::Socket(Arc::clone(socket)),
            Self::Std(stream) => Self::Std(*stream),
            Self::Object(object, mode) => Self::Object(Arc::clone(object), mode.clone()),
        }
    }
}

/// Режим конца канала: ждёт ли он (фаза 66b).
///
/// Общий у копий дескриптора (`dup`) — как флаг открытого файла в Unix:
/// `fcntl(F_SETFL)` на одной копии меняет и другую. Канал рождается
/// неблокирующим — так [`SYS_PIPE`](user_abi::SYS_PIPE) работал с фазы 39,
/// и на этом стоят программы на Rust; ждущим его делает `SYS_FDCTL`.
#[derive(Clone)]
struct Mode(Arc<AtomicBool>);

impl Mode {
    fn new(nonblock: bool) -> Self {
        Self(Arc::new(AtomicBool::new(nonblock)))
    }

    fn nonblock(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    fn set(&self, nonblock: bool) {
        self.0.store(nonblock, Ordering::Relaxed);
    }
}

/// Конец ждущего канала, взятый из таблицы, чтобы ждать вне её замка.
pub enum Waiting {
    Read(pipe::Reader),
    Write(pipe::Writer),
}

/// Почему не получилось.
#[derive(Debug, Clone, Copy)]
pub enum FileError {
    /// Файловая система не смонтирована.
    NoFilesystem,
    /// Дескриптора с таким номером у программы нет.
    BadFd,
    /// Все [`MAX_OPEN_FILES`] мест заняты.
    TooManyFiles,
    /// Отказала файловая система — включая отказ в правах.
    Vfs(VfsError),
    /// Позиция ушла за пределы того, что представимо: до начала файла или за
    /// границу 64 бит.
    BadOffset,
    /// У конца канала нет ни позиции, ни списка имён: `seek` и перечисление к
    /// нему не относятся.
    NotSeekable,
    /// Канал сказал своё: писать некому либо прямо сейчас нечего читать.
    Pipe(PipeError),
}

/// Чем оказался дескриптор — ответ [`Table::describe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FdKind {
    File,
    Directory,
    /// Конец канала. Отдельный вид, а не «файл нулевой длины»: библиотека
    /// выбирает по нему способ буферизации, и труба, назвавшаяся файлом,
    /// получила бы вывод, который не появляется, пока не наберётся килобайт.
    Pipe,
    /// Сокет (фаза 65a).
    Socket,
    /// Объект слоя Linux (фаза 71e).
    Object,
}

/// Что ядро знает об открытом дескрипторе — ответ [`Table::describe`].
#[derive(Debug, Clone, Copy)]
pub struct FdInfo {
    pub size: u64,
    pub mode: u16,
    pub uid: u32,
    pub gid: u32,
    pub kind: FdKind,
}

/// От чего считается смещение в [`Table::seek`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Whence {
    /// От начала файла.
    Set,
    /// От текущей позиции.
    Current,
    /// От конца файла.
    End,
}

/// Таблица дескрипторов одной программы. Место `i` — это дескриптор
/// `i + FD_FIRST`.
pub struct Table {
    /// Места `FD_FIRST..`; растёт по мере надобности до [`Table::limit`]
    /// (фаза 71h — у программы Linux мест до [`LINUX_MAX_FILES`]).
    slots: alloc::vec::Vec<Option<Slot>>,
    /// Номера 0, 1 и 2 программы Linux (фаза 71d). У родной программы они
    /// пусты и не используются: её стандартные потоки — не места таблицы.
    std: [Option<Slot>; FD_FIRST],
    /// Номера 0–2 — места таблицы (программа Linux).
    linux: bool,
    /// `FD_CLOEXEC` по номеру дескриптора: закрыть при `execve`.
    cloexec: BTreeSet<usize>,
    /// Владелец POSIX-блокировок этого процесса (08.11.2026): номер таблицы,
    /// выданный при первой блокировке; ноль — блокировок не брали, снимать
    /// при `close` нечего. Таблица одна на процесс (потоки делят её), `fork`
    /// даёт новую, `execve` — та же: ровно жизнь владельца POSIX.
    lock_owner: usize,
}

/// Номера владельцев POSIX-блокировок; ноль не выдаётся.
static NEXT_LOCK_OWNER: AtomicUsize = AtomicUsize::new(1);

/// Чья блокировка (`SYS_FLOCK`, `fcntl` слоя Linux).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LockScope {
    /// `F_SETLK` POSIX — процесс.
    Process,
    /// `F_OFD_SETLK` — открытый файл.
    Open,
    /// `flock(2)` — открытый файл, весь файл, своё пространство.
    Flock,
}

impl Drop for Table {
    /// Процесс ушёл — его POSIX-блокировки тоже.
    fn drop(&mut self) {
        if self.lock_owner != 0 {
            crate::fs::locks::release(crate::fs::locks::Owner::Process(self.lock_owner));
        }
    }
}

/// Сколько дескрипторов у программы Linux (фаза 71h): Chromium держит их
/// сотнями — сокеты, разделяемая память, концы каналов детей. Родной программе
/// по-прежнему [`MAX_OPEN_FILES`] — это её договор.
///
/// 65536 с 01.11 — жёсткий предел (`RLIMIT_NOFILE`), мягкий — 1024, как у
/// Linux. Java поднимает мягкий до жёсткого и держит по дескриптору на
/// каждый запущенный процесс до сборки мусора: Rider, перезапускающий
/// фоновую службу каждые несколько секунд, упирался в 1024 («Too many open
/// files» у `ProcessBuilder`). Таблица растёт по мере надобности.
pub const LINUX_MAX_FILES: usize = 65536;

/// Пустое место — для ответа о номере за концом выросшей части таблицы.
static EMPTY: Option<Slot> = None;

impl Table {
    #[must_use]
    pub const fn new() -> Self {
        Self { slots: alloc::vec::Vec::new(), std: [const { None }; FD_FIRST], linux: false, cloexec: BTreeSet::new(), lock_owner: 0 }
    }

    /// Таблица программы Linux: номера 0–2 заняты стандартными потоками и
    /// дальше ведут себя как всякий дескриптор (фаза 71d).
    #[must_use]
    pub const fn new_linux() -> Self {
        Self {
            slots: alloc::vec::Vec::new(),
            std: [Some(Slot::Std(0)), Some(Slot::Std(1)), Some(Slot::Std(2))],
            linux: true,
            cloexec: BTreeSet::new(),
            lock_owner: 0,
        }
    }

    /// Копия таблицы для `fork` (фаза 71d): те же открытые файлы и концы
    /// каналов — ссылками, с общими позициями, как у `dup`.
    #[must_use]
    pub fn fork(&self) -> Self {
        let copy = |slot: &Option<Slot>| slot.as_ref().map(Slot::copy);
        Self {
            slots: self.slots.iter().map(copy).collect(),
            std: core::array::from_fn(|index| copy(&self.std[index])),
            linux: self.linux,
            cloexec: self.cloexec.clone(),
            // POSIX-блокировки ребёнку не наследуются: у него свой владелец.
            lock_owner: 0,
        }
    }

    /// Место таблицы под номером `fd`. У программы Linux номер — `int`:
    /// значат только младшие 32 бита регистра (фаза 71h).
    fn cell(&self, fd: usize) -> Result<&Option<Slot>, FileError> {
        let fd = if self.linux { fd as u32 as usize } else { fd };
        if fd < FD_FIRST && self.linux {
            return Ok(&self.std[fd]);
        }
        let index = self.index_of(fd)?;
        Ok(self.slots.get(index).unwrap_or(&EMPTY))
    }

    /// Сколько номеров дескрипторов (сверх 0–2) у программы может быть.
    fn limit(&self) -> usize {
        if self.linux { LINUX_MAX_FILES } else { MAX_OPEN_FILES }
    }

    /// Номер места в таблице по дескриптору.
    fn index_of(&self, fd: usize) -> Result<usize, FileError> {
        fd.checked_sub(FD_FIRST).filter(|index| *index < self.limit()).ok_or(FileError::BadFd)
    }

    fn cell_mut(&mut self, fd: usize) -> Result<&mut Option<Slot>, FileError> {
        let fd = if self.linux { fd as u32 as usize } else { fd };
        if fd < FD_FIRST && self.linux {
            return Ok(&mut self.std[fd]);
        }
        let index = self.index_of(fd)?;
        if index >= self.slots.len() {
            self.slots.try_reserve(index + 1 - self.slots.len()).map_err(|_| FileError::TooManyFiles)?;
            self.slots.resize_with(index + 1, || None);
        }
        Ok(&mut self.slots[index])
    }

    /// Положить в свободное место `fd`; `FD_CLOEXEC` у нового — снят.
    fn put(&mut self, fd: usize, slot: Slot) {
        let old = match self.cell_mut(fd) {
            Ok(cell) => cell.replace(slot),
            Err(_) => None,
        };
        // `dup2` поверх открытого — это его закрытие (блокировки POSIX).
        if let Some(old) = old {
            self.release_posix(&old);
        }
        self.set_cloexec(fd, false);
    }

    /// Закрыт дескриптор файла: POSIX снимает **все** блокировки процесса на
    /// этом файле, через какой бы дескриптор их ни брали.
    fn release_posix(&self, slot: &Slot) {
        if self.lock_owner == 0 {
            return;
        }
        if let Slot::File(open) = slot {
            if let Some(key) = open.node.file_id() {
                crate::fs::locks::release_file(key, crate::fs::locks::Owner::Process(self.lock_owner));
            }
        }
    }

    /// Блокировка (08.11.2026): `query` — `GETLK` (ответ — мешающая
    /// блокировка или `None`), иначе взять/снять (`kind == None`); ответ
    /// `Some` — занято, и вот кем. Не ждёт: ждёт вызывающий, вне замка
    /// программы. `pid` — что ответить чужому `GETLK` о блокировке процесса.
    #[allow(clippy::too_many_arguments)]
    pub fn lock(
        &mut self,
        fd: usize,
        scope: LockScope,
        query: bool,
        kind: Option<crate::fs::locks::Kind>,
        start: u64,
        end: u64,
        pid: i32,
    ) -> Result<Option<crate::fs::locks::Lock>, FileError> {
        use crate::fs::locks::{self, Kind, Owner, Space};
        let open = match self.cell(fd)?.as_ref() {
            Some(Slot::File(open)) => Arc::clone(open),
            Some(_) => return Err(FileError::Vfs(VfsError::WrongKind)),
            None => return Err(FileError::BadFd),
        };
        // Файловая система без номеров (FAT, initrd) — ключа нет.
        let key = open.node.file_id().ok_or(FileError::Vfs(VfsError::Unsupported))?;
        let (owner, space, pid) = match scope {
            LockScope::Process => {
                if self.lock_owner == 0 {
                    self.lock_owner = NEXT_LOCK_OWNER.fetch_add(1, Ordering::Relaxed);
                }
                (Owner::Process(self.lock_owner), Space::Record, pid)
            }
            LockScope::Open | LockScope::Flock => {
                open.ofd_locked.store(true, Ordering::Relaxed);
                let space = if scope == LockScope::Flock { Space::Flock } else { Space::Record };
                (Owner::Open(Arc::as_ptr(&open) as usize), space, -1)
            }
        };
        if query {
            return Ok(locks::conflict(key, owner, space, kind.unwrap_or(Kind::Write), start, end));
        }
        Ok(locks::set(key, owner, space, kind, start, end, pid).err())
    }

    /// Наименьший свободный номер не меньше `min` (у Linux — считая 0–2).
    fn free_fd(&self, min: usize) -> Result<usize, FileError> {
        let first = if self.linux { 0 } else { FD_FIRST };
        (first.max(min)..FD_FIRST + self.limit())
            .find(|&fd| matches!(self.cell(fd), Ok(None)))
            .ok_or(FileError::TooManyFiles)
    }

    /// Стандартный поток за дескриптором: `Some(0..=2)` — читать и писать
    /// прежним путём (терминал, канал запускающего, журнал), `None` — место
    /// таблицы. У родной программы это просто номера 0–2.
    #[must_use]
    pub fn std_target(&self, fd: usize) -> Option<usize> {
        if !self.linux && fd < FD_FIRST {
            return Some(fd);
        }
        // Копия стандартного потока (`dup(0..2)` родной программы, 22.12) —
        // место таблицы со своим номером, ведёт туда же.
        match self.cell(fd) {
            Ok(Some(Slot::Std(stream))) => Some(usize::from(*stream)),
            _ => None,
        }
    }

    /// Поставить или снять `FD_CLOEXEC`.
    pub fn set_cloexec(&mut self, fd: usize, on: bool) {
        let fd = fd as u32 as usize;
        if on {
            self.cloexec.insert(fd);
        } else {
            self.cloexec.remove(&fd);
        }
    }

    /// Стоит ли `FD_CLOEXEC`; `Err` — дескриптора нет.
    pub fn cloexec(&self, fd: usize) -> Result<bool, FileError> {
        match self.cell(fd)? {
            Some(_) => Ok(self.cloexec.contains(&(fd as u32 as usize))),
            None => Err(FileError::BadFd),
        }
    }

    /// Закрыть всё, что помечено `FD_CLOEXEC` (`execve`). Возвращает,
    /// сколько закрыто.
    pub fn close_on_exec(&mut self) -> usize {
        let mut closed = 0;
        for fd in core::mem::take(&mut self.cloexec) {
            if self.close(fd).is_ok() {
                closed += 1;
            }
        }
        closed
    }

    /// Занят ли номер.
    #[must_use]
    pub fn is_open(&self, fd: usize) -> bool {
        matches!(self.cell(fd), Ok(Some(_)))
    }

    /// Кто стоит за номером — открытый файл, а не номер (12.11, для `epoll`:
    /// номер, закрытый и выданный другому, — уже другой файл, и события
    /// старой записи ему не принадлежат). `None` — номер свободен.
    #[must_use]
    pub fn identity(&self, fd: usize) -> Option<usize> {
        Some(match self.cell(fd).ok()?.as_ref()? {
            Slot::File(open) => Arc::as_ptr(open) as usize,
            Slot::PipeRead(reader, _) => reader.id(),
            Slot::PipeWrite(writer, _) => writer.id(),
            Slot::Socket(sock) => Arc::as_ptr(sock) as usize,
            Slot::Std(n) => usize::from(*n) + 1,
            Slot::Object(object, _) => Arc::as_ptr(object) as *const () as usize,
        })
    }

    /// Положить объект слоя Linux (фаза 71e).
    pub fn install_object(&mut self, object: Arc<dyn Object>, nonblock: bool) -> Result<usize, FileError> {
        let fd = self.free_fd(0)?;
        self.put(fd, Slot::Object(object, Mode::new(nonblock)));
        Ok(fd)
    }

    /// Объект за дескриптором и «не ждать» — ссылкой, чтобы работать вне
    /// замка. `None` — там не объект.
    #[must_use]
    pub fn object(&self, fd: usize) -> Option<(Arc<dyn Object>, bool)> {
        match self.cell(fd).ok()?.as_ref()? {
            Slot::Object(object, mode) => Some((Arc::clone(object), mode.nonblock())),
            _ => None,
        }
    }

    /// Срок, к которому готовность дескриптора может смениться сама.
    #[must_use]
    pub fn deadline(&self, fd: usize) -> Option<u64> {
        match self.cell(fd).ok()?.as_ref()? {
            Slot::Object(object, _) => object.deadline(),
            _ => None,
        }
    }

    /// Ссылка на открытое за `fd` — для передачи (`SCM_RIGHTS`).
    pub fn handle(&self, fd: usize) -> Result<Handle, FileError> {
        Ok(Handle(self.cell(fd)?.as_ref().ok_or(FileError::BadFd)?.copy()))
    }

    /// Положить переданное на наименьший свободный номер.
    pub fn install_handle(&mut self, handle: Handle) -> Result<usize, FileError> {
        let fd = self.free_fd(0)?;
        self.put(fd, handle.0);
        Ok(fd)
    }

    /// Открыть файл от имени `cred`.
    ///
    /// Права проверяются здесь и только здесь: дальше дескриптор уже открыт, и
    /// перепроверять его на каждом чтении не нужно — ровно так же, как в Unix,
    /// где смена прав не отбирает уже открытый файл.
    pub fn open(&mut self, cred: Credentials, path: &str, flags: usize) -> Result<usize, FileError> {
        let handle = Self::open_handle(cred, path, flags)?;
        self.install_handle(handle)
    }

    /// The file-system half of [`Table::open`] (path lookup, directory
    /// snapshot, truncation) without a table, so callers run it outside the
    /// process lock and only [`Table::install_handle`] the result under it
    /// (21.11.2026: D2R's load did 155k `openat` in 30 s on an exFAT stick,
    /// 0.1 ms each, all while every other thread's call waited at the lock).
    pub fn open_handle(cred: Credentials, path: &str, flags: usize) -> Result<Handle, FileError> {
        let writable = flags & O_WRITE != 0;
        let want = if writable { Access::WRITE } else { Access::READ };

        let node = match crate::fs::resolve_as(cred, path, want) {
            Some(Ok(node)) => node,
            // Файла нет, но просили создать. Создаём — от имени того же
            // сеанса и в том каталоге, который назвал путь; право писать в этот
            // каталог спросит `create_as`.
            Some(Err(VfsError::NotFound)) if flags & O_CREATE != 0 => {
                crate::fs::create_as(cred, path, DEFAULT_MODE)
                    .ok_or(FileError::NoFilesystem)?
                    .map_err(FileError::Vfs)?
            }
            Some(Err(err)) => return Err(FileError::Vfs(err)),
            None => return Err(FileError::NoFilesystem),
        };

        // Каталог открывается на перечисление, и только на него: писать в
        // каталог программе нечем — имена в нём заводит `mkdir`, а не запись
        // байтов, — и открытый на запись каталог был бы дескриптором, любое
        // использование которого ошибка.
        let directory = node.metadata().kind == NodeKind::Directory;
        if directory && writable {
            return Err(FileError::Vfs(VfsError::WrongKind));
        }

        // Список читается сразу: снимок фиксируется в момент открытия. См.
        // `Open::entries` — там же сказано, почему это обещание, а не экономия.
        let entries = if directory {
            Some(node.list().map_err(FileError::Vfs)?)
        } else {
            None
        };

        let truncated = flags & O_TRUNC != 0 && writable;
        if truncated {
            node.truncate(0).map_err(FileError::Vfs)?;
        }

        Ok(Handle(Slot::File(Arc::new(Open {
            held: crate::fs::orphan::hold(&*node),
            node: Arc::from(node),
            offset: AtomicU64::new(0),
            pos: crate::sync::Mutex::new(()),
            writable,
            entries,
            append: AtomicBool::new(false),
            ofd_locked: AtomicBool::new(false),
            // С 22.12 путь помнит и открытый на чтение: «Кто держит файл»
            // Диспетчера задач. Событие записи по-прежнему только у писавшего
            // (`wrote`, см. `Drop`).
            path: Some(alloc::boxed::Box::from(path)),
            wrote: AtomicBool::new(truncated),
        }))))
    }

    /// Положить в таблицу узел, сделанный ядром в памяти (фаза 71c): файлы
    /// `/proc` и устройства `/dev` программ Linux.
    pub fn install_node(&mut self, node: Arc<dyn Node>, writable: bool) -> Result<usize, FileError> {
        let fd = self.free_fd(0)?;
        // Каталог в памяти (`/proc`, фаза 71h) — со снимком имён, как у
        // открытого с диска.
        let entries = if node.metadata().kind == NodeKind::Directory { node.list().ok() } else { None };
        self.put(fd, Slot::File(Arc::new(Open { held: crate::fs::orphan::hold(&*node), node, offset: AtomicU64::new(0), pos: crate::sync::Mutex::new(()), writable, entries, append: AtomicBool::new(false), ofd_locked: AtomicBool::new(false), path: None, wrote: AtomicBool::new(false) })));
        Ok(fd)
    }

    /// Создать файл с заданными правами и открыть его на запись.
    ///
    /// Отличается от [`Table::open`] с `O_CREATE` двумя вещами, и обе намеренны:
    /// права берутся у вызывающего, а занятое имя — отказ, а не «обрежу». См.
    /// `SYS_CREATE` в договоре, где сказано, кому это нужно и почему.
    ///
    /// Права обрезаются до девяти бит **здесь**, а не у вызывающего: число
    /// пришло из третьего кольца, и тип узла задаёт файловая система, а не
    /// программа.
    pub fn create(
        &mut self,
        cred: Credentials,
        path: &str,
        mode: u16,
    ) -> Result<usize, FileError> {
        let node = crate::fs::create_as(cred, path, mode & 0o777)
            .ok_or(FileError::NoFilesystem)?
            .map_err(FileError::Vfs)?;

        let fd = self.free_fd(0)?;
        self.put(fd, Slot::File(Arc::new(Open {
            held: crate::fs::orphan::hold(&*node),
            node: Arc::from(node),
            offset: AtomicU64::new(0),
            pos: crate::sync::Mutex::new(()),
            writable: true,
            entries: None,
            append: AtomicBool::new(false),
            ofd_locked: AtomicBool::new(false),
            path: Some(alloc::boxed::Box::from(path)),
            wrote: AtomicBool::new(false),
        })));
        Ok(fd)
    }

    /// Записать в дескриптор. Возвращает, сколько записано.
    pub fn write(&mut self, fd: usize, data: &[u8]) -> Result<usize, FileError> {
        match self.cell_mut(fd)?.as_mut().ok_or(FileError::BadFd)? {
            Slot::File(open) => {
                if !open.writable {
                    return Err(FileError::Vfs(VfsError::PermissionDenied));
                }
                let at = if open.append.load(Ordering::Relaxed) {
                    open.node.metadata().size
                } else {
                    open.offset.load(Ordering::Relaxed)
                };
                let written = open.node.write_at(at, data).map_err(FileError::Vfs)?;
                open.offset.store(at + written as u64, Ordering::Relaxed);
                if open.path.is_some() {
                    open.wrote.store(true, Ordering::Relaxed);
                }
                Ok(written)
            }
            // Запись в канал через дескриптор **не ждёт** места, и это не
            // упрощение. Таблица дескрипторов лежит под локом всей программы:
            // задача, уснувшая с ним в руках, останавливает вместе с собой
            // всякого, кто в эту таблицу заглянет. Ждать умеет стандартный
            // вывод (см. `Program::stdout`) — он живёт не в таблице.
            Slot::PipeWrite(writer, _) => writer.write(data, false).map_err(FileError::Pipe),
            // Сокет пишется в `sock.rs`, вне замка: сюда он не доходит.
            // Стандартный поток пишется прежним путём (`std_target`).
            Slot::PipeRead(..) | Slot::Socket(_) | Slot::Std(_) | Slot::Object(..) => Err(FileError::Vfs(VfsError::PermissionDenied)),
        }
    }

    /// Поставить или снять `O_APPEND` у открытого файла (фаза 74).
    pub fn set_append(&self, fd: usize, on: bool) -> Result<(), FileError> {
        match self.cell(fd)?.as_ref().ok_or(FileError::BadFd)? {
            Slot::File(open) => {
                open.append.store(on, Ordering::Relaxed);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// Стоит ли `O_APPEND` (для `F_GETFL`).
    #[must_use]
    pub fn append(&self, fd: usize) -> bool {
        matches!(self.cell(fd), Ok(Some(Slot::File(open))) if open.append.load(Ordering::Relaxed))
    }

    /// Взять очередную запись каталога. `None` — записи кончились.
    ///
    /// Позиция та же, что у файла: перечисление проходит каталог один раз, и
    /// заводить для него второй счётчик значило бы объяснять, какой из двух
    /// двигает `seek`.
    pub fn next_entry(&mut self, fd: usize) -> Result<Option<DirEntry>, FileError> {
        let open = Self::as_file(self.cell_mut(fd)?.as_mut())?;
        let entries = open.entries.as_ref().ok_or(FileError::Vfs(VfsError::WrongKind))?;

        let at = open.offset.load(Ordering::Relaxed) as usize;
        let Some(entry) = entries.get(at) else {
            return Ok(None);
        };
        open.offset.store(at as u64 + 1, Ordering::Relaxed);
        Ok(Some(entry.clone()))
    }

    /// Дописать к снимку только что открытого каталога `fd` его символьные
    /// ссылки (22.12, таблица `linux::links`: имя и длина текста). Запись —
    /// вид «файл» с `mode` `S_IFLNK`: программа, которая о ссылках не знает,
    /// в такую не спустится. Имена, которые на диске уже есть, не дублируются.
    /// Не каталог или открытый файл уже общий — ничего.
    pub fn add_links(&mut self, fd: usize, names: Vec<(alloc::string::String, u64)>) {
        if names.is_empty() {
            return;
        }
        let Ok(Some(Slot::File(open))) = self.cell_mut(fd) else { return };
        let Some(open) = Arc::get_mut(open) else { return };
        let Some(entries) = open.entries.as_mut() else { return };
        for (name, size) in names {
            if entries.iter().any(|entry| entry.name == name) {
                continue;
            }
            if entries.try_reserve(1).is_err() {
                return;
            }
            entries.push(DirEntry {
                name,
                kind: NodeKind::File,
                size,
                mode: (user_abi::MODE_SYMLINK | 0o777) as u16,
                uid: 0,
                gid: 0,
                mtime: 0,
            });
        }
    }

    /// Узел за дескриптором — чтобы отобразить его в память.
    ///
    /// Отдаётся клон `Arc`, и в этом весь смысл: с этого мгновения у файла два
    /// владельца, дескриптор и отображение, и закрытие первого второго не
    /// трогает. Смещение дескриптора при этом **не** участвует — у отображения
    /// своё, пришедшее аргументом; читать один файл через `read` и через
    /// отображение одновременно позволено, и позиции у них разные.
    ///
    /// Отображать можно только обычный файл. Каталог и канал отвергаются здесь,
    /// а не в вызывающем: что такое «страница каталога», не знает никто, а у
    /// канала нет ни длины, ни смещения — читать его можно только вперёд и
    /// только один раз.
    pub fn node(&self, fd: usize) -> Result<Arc<dyn Node>, FileError> {
        match self.cell(fd)?.as_ref() {
            Some(Slot::File(open)) => {
                if open.entries.is_some() {
                    return Err(FileError::Vfs(VfsError::WrongKind));
                }
                Ok(Arc::clone(&open.node))
            }
            Some(Slot::PipeRead(..) | Slot::PipeWrite(..) | Slot::Socket(_) | Slot::Std(_) | Slot::Object(..)) => {
                Err(FileError::Vfs(VfsError::WrongKind))
            }
            None => Err(FileError::BadFd),
        }
    }

    /// The open regular file (or directory) behind `fd`, to read or write it
    /// outside the process lock ([`FileIo`]). `None` - something else (pipe,
    /// socket, standard stream, Linux object: they keep their own paths), or
    /// `fileio off` ([`UNLOCKED_IO`]).
    #[must_use]
    pub fn file_io(&self, fd: usize) -> Option<FileIo> {
        if !UNLOCKED_IO.load(Ordering::Relaxed) {
            return None;
        }
        match self.cell(fd).ok()?.as_ref()? {
            Slot::File(open) => Some(FileIo(Arc::clone(open))),
            _ => None,
        }
    }

    /// Что открыто в таблице — для Диспетчера задач (22.12, `SYS_PROCINFO`):
    /// дескриптор, вид (`file`, `dir`, `pipe`, `socket`, `std`, `object`) и
    /// путь, по которому открыли (пусто — безымянное или открытое ядром).
    #[must_use]
    pub fn open_list(&self) -> Vec<(usize, &'static str, alloc::string::String)> {
        let named = |slot: &Slot| -> (&'static str, alloc::string::String) {
            match slot {
                Slot::File(open) => {
                    let kind = if open.entries.is_some() { "dir" } else { "file" };
                    let path = open.path.as_deref().map(alloc::string::String::from);
                    #[cfg(target_arch = "x86_64")]
                    let path = path.or_else(|| crate::linux::mapnames::name_of(&open.node));
                    (kind, path.unwrap_or_default())
                }
                Slot::PipeRead(..) | Slot::PipeWrite(..) => ("pipe", alloc::string::String::new()),
                Slot::Socket(_) => ("socket", alloc::string::String::new()),
                Slot::Std(_) => ("std", alloc::string::String::new()),
                Slot::Object(..) => ("object", alloc::string::String::new()),
            }
        };
        let mut out = Vec::new();
        if self.linux {
            for (fd, slot) in self.std.iter().enumerate() {
                if let Some(slot) = slot {
                    let (kind, path) = named(slot);
                    out.push((fd, kind, path));
                }
            }
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if let Some(slot) = slot {
                let (kind, path) = named(slot);
                out.push((index + FD_FIRST, kind, path));
            }
        }
        out
    }

    /// Узел за дескриптором — файл **или каталог** (`fchmod`, фаза 74: .NET
    /// ставит права каталогу своих именованных мьютексов по дескриптору).
    pub fn file_or_dir(&self, fd: usize) -> Result<Arc<dyn Node>, FileError> {
        match self.cell(fd)?.as_ref() {
            Some(Slot::File(open)) => Ok(Arc::clone(&open.node)),
            Some(_) => Err(FileError::Vfs(VfsError::WrongKind)),
            None => Err(FileError::BadFd),
        }
    }

    /// Прочитать из дескриптора в буфер. Возвращает, сколько прочитано; ноль —
    /// это конец файла, а не ошибка.
    pub fn read(&mut self, fd: usize, buf: &mut [u8]) -> Result<usize, FileError> {
        match self.cell_mut(fd)?.as_mut().ok_or(FileError::BadFd)? {
            Slot::File(open) => {
                // У каталога байтов нет: читать его как файл — это вопрос не к
                // правам, а к тому, что такое каталог. Программа, спутавшая одно
                // с другим, узнает об этом здесь, а не получит содержимое чужого
                // формата.
                if open.entries.is_some() {
                    return Err(FileError::Vfs(VfsError::WrongKind));
                }
                let at = open.offset.load(Ordering::Relaxed);
                let read = open.node.read_at(at, buf).map_err(FileError::Vfs)?;
                // Смещение двигается на прочитанное, а не на запрошенное: у
                // конца файла это разные числа, и второе увело бы следующее
                // чтение за конец.
                open.offset.store(at + read as u64, Ordering::Relaxed);
                Ok(read)
            }
            // Не ждёт по той же причине, что и запись выше.
            Slot::PipeRead(reader, _) => reader.read(buf, false).map_err(FileError::Pipe),
            Slot::PipeWrite(..) | Slot::Socket(_) | Slot::Std(_) | Slot::Object(..) => Err(FileError::Vfs(VfsError::PermissionDenied)),
        }
    }

    /// Передвинуть позицию и вернуть новую.
    ///
    /// Позиция за концом файла разрешена: так делают все, кто пишет разрежённые
    /// файлы, и запрещать это на уровне дескриптора нельзя — вопрос, что
    /// произойдёт при записи туда, решает файловая система, а не таблица.
    /// Отрицательная позиция запрещена: она не значит ничего, и её молчаливое
    /// обрезание до нуля превратило бы ошибку в счёте программы в тихо неверные
    /// данные.
    pub fn seek(&mut self, fd: usize, offset: i64, whence: Whence) -> Result<u64, FileError> {
        let open = Self::as_file(self.cell_mut(fd)?.as_mut())?;
        let base = match whence {
            Whence::Set => 0,
            Whence::Current => open.offset.load(Ordering::Relaxed),
            // Размер спрашивается у узла, а не запоминается при открытии: файл
            // мог вырасти с тех пор — в том числе от записи через этот же
            // дескриптор.
            Whence::End => open.node.metadata().size,
        };

        let Some(position) = base.checked_add_signed(offset) else {
            return Err(FileError::BadOffset);
        };
        open.offset.store(position, Ordering::Relaxed);
        Ok(position)
    }

    /// Закрыть дескриптор.
    pub fn close(&mut self, fd: usize) -> Result<(), FileError> {
        self.take(fd).map(drop)
    }

    /// Снять дескриптор с таблицы, а сам файл отдать вызывающему (14.12):
    /// последняя ссылка на файл общей папки закрывает его на сервере (SMB
    /// CLOSE ждёт ответа до 30 с) — `SYS_CLOSE` отпускает его уже без замка
    /// процесса, и тот, кто спрашивает процесс (стол, его потоки), не ждёт
    /// сети.
    pub fn take(&mut self, fd: usize) -> Result<Taken, FileError> {
        let taken = self.cell_mut(fd)?.take();
        self.set_cloexec(fd, false);
        match taken {
            Some(slot) => {
                self.release_posix(&slot);
                Ok(Taken(slot))
            }
            None => Err(FileError::BadFd),
        }
    }

    /// Занять место под читающий конец канала.
    ///
    /// Отдельно от [`Table::open`] потому, что открывать нечего: канал уже
    /// существует, таблице нужно только место под его конец.
    pub fn install_read(&mut self, reader: pipe::Reader) -> Result<usize, FileError> {
        let fd = self.free_fd(0)?;
        self.put(fd, Slot::PipeRead(reader, Mode::new(true)));
        Ok(fd)
    }

    /// То же для пишущего конца.
    pub fn install_write(&mut self, writer: pipe::Writer) -> Result<usize, FileError> {
        let fd = self.free_fd(0)?;
        self.put(fd, Slot::PipeWrite(writer, Mode::new(true)));
        Ok(fd)
    }

    /// Занять место под сокет (фаза 65a).
    pub fn install_socket(&mut self, socket: super::sock::Sock) -> Result<usize, FileError> {
        let fd = self.free_fd(0)?;
        self.put(fd, Slot::Socket(Arc::new(socket)));
        Ok(fd)
    }

    /// Сокет за дескриптором — `None`, если там не сокет. Отдаётся ссылка:
    /// работают с ним после того, как замок программы отпущен.
    #[must_use]
    pub fn socket(&self, fd: usize) -> Option<Arc<super::sock::Sock>> {
        match self.cell(fd).ok()?.as_ref()? {
            Slot::Socket(socket) => Some(Arc::clone(socket)),
            _ => None,
        }
    }

    /// Конец **ждущего** канала за дескриптором — копией, чтобы ждать вне
    /// замка программы (фаза 66b). `None` — там не канал или канал не ждёт:
    /// тогда работает обычный путь через таблицу.
    #[must_use]
    pub fn waiting_pipe(&self, fd: usize) -> Option<Waiting> {
        match self.cell(fd).ok()?.as_ref()? {
            Slot::PipeRead(reader, mode) if !mode.nonblock() => Some(Waiting::Read(reader.clone())),
            Slot::PipeWrite(writer, mode) if !mode.nonblock() => Some(Waiting::Write(writer.clone())),
            _ => None,
        }
    }

    /// Включить или снять «не ждать» (`SYS_FDCTL`). У файла — ничего: он не
    /// ждёт никогда.
    pub fn set_nonblock(&self, fd: usize, on: bool) -> Result<(), FileError> {
        match self.cell(fd)?.as_ref().ok_or(FileError::BadFd)? {
            Slot::PipeRead(_, mode) | Slot::PipeWrite(_, mode) | Slot::Object(_, mode) => mode.set(on),
            Slot::Socket(socket) => socket.set_nonblock(on),
            Slot::File(_) | Slot::Std(_) => {}
        }
        Ok(())
    }

    /// Не ждёт ли дескриптор. Файл — `true`: ждать ему нечего.
    /// Режим доступа для `fcntl(F_GETFL)` программы Linux (фаза 71h):
    /// `O_RDONLY` (0), `O_WRONLY` (1) или `O_RDWR` (2) — как открыто.
    pub fn access_mode(&self, fd: usize) -> Result<u32, FileError> {
        Ok(match self.cell(fd)?.as_ref().ok_or(FileError::BadFd)? {
            Slot::File(open) => {
                if open.writable {
                    2
                } else {
                    0
                }
            }
            Slot::PipeRead(..) => 0,
            Slot::PipeWrite(..) => 1,
            Slot::Socket(_) | Slot::Object(..) => 2,
            Slot::Std(0) => 0,
            Slot::Std(_) => 1,
        })
    }

    pub fn nonblock(&self, fd: usize) -> Result<bool, FileError> {
        Ok(match self.cell(fd)?.as_ref().ok_or(FileError::BadFd)? {
            Slot::PipeRead(_, mode) | Slot::PipeWrite(_, mode) | Slot::Object(_, mode) => mode.nonblock(),
            Slot::Socket(socket) => socket.nonblock(),
            Slot::File(_) | Slot::Std(_) => true,
        })
    }

    /// Копия читающего конца из этого дескриптора.
    ///
    /// Копия, а не изъятие: тот, кто отдаёт конец запускаемой задаче, свой
    /// дескриптор сохраняет — и обязан закрыть его сам. Правило неудобное, но
    /// честное: закрыть чужой дескриптор внутри `launch` значило бы сделать то,
    /// о чём программа не просила. Цена ошибки при этом названа в договоре:
    /// незакрытый конец — это конец файла, который не наступит никогда.
    pub fn read_end(&self, fd: usize) -> Result<pipe::Reader, FileError> {
        match self.cell(fd)?.as_ref().ok_or(FileError::BadFd)? {
            Slot::PipeRead(reader, _) => Ok(reader.clone()),
            _ => Err(FileError::Vfs(VfsError::WrongKind)),
        }
    }

    /// Канал за дескриптором для журнала: `(адрес, читателей, писателей)`.
    #[must_use]
    pub fn pipe_state(&self, fd: usize) -> Option<(usize, usize, usize)> {
        match self.cell(fd).ok()?.as_ref()? {
            Slot::PipeRead(reader, _) => Some(reader.state()),
            Slot::PipeWrite(writer, _) => Some(writer.state()),
            _ => None,
        }
    }

    /// Копия пишущего конца из этого дескриптора.
    pub fn write_end(&self, fd: usize) -> Result<pipe::Writer, FileError> {
        match self.cell(fd)?.as_ref().ok_or(FileError::BadFd)? {
            Slot::PipeWrite(writer, _) => Ok(writer.clone()),
            _ => Err(FileError::Vfs(VfsError::WrongKind)),
        }
    }

    /// Место таблицы как файл.
    fn as_file(slot: Option<&mut Slot>) -> Result<&Open, FileError> {
        match slot.ok_or(FileError::BadFd)? {
            Slot::File(open) => Ok(open),
            _ => Err(FileError::NotSeekable),
        }
    }

    /// Продублировать дескриптор. `to` — [`user_abi::DUP_ANY`] либо номер,
    /// который надо занять.
    ///
    /// Копируется **ссылка**, а не открытый файл: позиция, права и снимок
    /// каталога у копий общие. Для концов канала «копия» означает ещё и то,
    /// что живых концов стало на один больше, — их считает сам канал, и без
    /// этого закрытие первой копии объявило бы конец файла тому, кто читает с
    /// другой стороны.
    ///
    /// Занятое место закрывается до того, как в него положат копию, и это
    /// единственный способ выполнить просьбу: два места с одним номером не
    /// бывают. Если копируют дескриптор сам в себя, не делается ничего — иначе
    /// закрытие места уничтожило бы то, что мы собираемся в него положить.
    pub fn dup(&mut self, fd: usize, to: usize) -> Result<usize, FileError> {
        let copy = self.copy_of(fd)?;

        let target = if to == user_abi::DUP_ANY {
            self.free_fd(0)?
        } else {
            // Стандартные потоки родной программы местами таблицы не
            // являются, и подменить их записью в ней нечем — см. договор
            // `SYS_DUP`. У программы Linux они места (фаза 71d).
            if self.cell(to).is_err() {
                return Err(FileError::Vfs(VfsError::Unsupported));
            }
            if to == fd {
                return Ok(fd);
            }
            to
        };

        self.put(target, copy);
        Ok(target)
    }

    /// `fcntl(F_DUPFD)`: копия на наименьший свободный номер не меньше `min`.
    pub fn dup_from(&mut self, fd: usize, min: usize) -> Result<usize, FileError> {
        let copy = self.copy_of(fd)?;
        let target = self.free_fd(min)?;
        self.put(target, copy);
        Ok(target)
    }

    /// Что положить в копию дескриптора. Стандартные потоки родной программы
    /// местами таблицы не являются, но копию получают (22.12, родной CoreCLR:
    /// `Console` и PAL делают `dup(0..2)`): место [`Slot::Std`] со своим
    /// номером, которое читается и пишется прежним путём (`std_target`), а
    /// закрывается само по себе.
    fn copy_of(&self, fd: usize) -> Result<Slot, FileError> {
        if !self.linux && fd < FD_FIRST {
            return Ok(Slot::Std(fd as u8));
        }
        Ok(self.cell(fd)?.as_ref().ok_or(FileError::BadFd)?.copy())
    }

    /// Что лежит за дескриптором — для `SYS_FSTAT` и `SYS_ISATTY`.
    ///
    /// Отдаёт готовые числа, а не узел: у канала узла нет вовсе, и вызывающему
    /// пришлось бы разбирать два случая там, где вопрос у него один.
    pub fn describe(&self, fd: usize) -> Result<FdInfo, FileError> {
        match self.cell(fd)?.as_ref() {
            Some(Slot::File(open)) => {
                let meta = open.node.metadata();
                Ok(FdInfo {
                    size: meta.size,
                    mode: meta.mode,
                    uid: meta.uid,
                    gid: meta.gid,
                    kind: match meta.kind {
                        NodeKind::Directory => FdKind::Directory,
                        NodeKind::File => FdKind::File,
                    },
                })
            }
            // У канала нет ни длины, ни владельца, ни прав: он не лежит на
            // носителе. Нули здесь — не заглушка, а единственный честный ответ,
            // и отличает канал от пустого файла поле `kind`.
            Some(Slot::PipeRead(..) | Slot::PipeWrite(..)) => Ok(FdInfo {
                size: 0,
                mode: 0,
                uid: 0,
                gid: 0,
                kind: FdKind::Pipe,
            }),
            Some(Slot::Socket(_)) => Ok(FdInfo {
                size: 0,
                mode: 0,
                uid: 0,
                gid: 0,
                kind: FdKind::Socket,
            }),
            // Стандартный поток описывает тот, кто знает, что за ним
            // (`std_target`): терминал или канал запускающего.
            Some(Slot::Std(_)) => Err(FileError::Vfs(VfsError::WrongKind)),
            Some(Slot::Object(..)) => Ok(FdInfo { size: 0, mode: 0o600, uid: 0, gid: 0, kind: FdKind::Object }),
            None => Err(FileError::BadFd),
        }
    }

    /// Готовность дескриптора: `(есть что читать, есть куда писать, другой
    /// конец закрыт)` — для `SYS_POLL`.
    ///
    /// Обычный файл готов всегда, и это не упрощение: у него нечего ждать —
    /// чтение с конца немедленно возвращает ноль, а запись идёт на носитель.
    /// Так отвечает `poll` на файл везде, где он есть.
    /// Читающий конец канала, в котором нет ни байта: `Some(true)`. Для
    /// `poll` программ Linux — пустой канал без писателей у Linux только
    /// `POLLHUP`, без `POLLIN` (см. `linux::poll`).
    pub fn pipe_empty(&self, fd: usize) -> Option<bool> {
        match self.cell(fd).ok()?.as_ref() {
            Some(Slot::PipeRead(reader, _)) => Some(!reader.has_data()),
            _ => None,
        }
    }

    /// Сколько байт можно прочитать сразу — `ioctl(FIONREAD)` программы Linux.
    /// Java спрашивает его на каждом чтении через `BufferedInputStream`.
    pub fn pending(&self, fd: usize) -> Result<usize, FileError> {
        Ok(match self.cell(fd)?.as_ref().ok_or(FileError::BadFd)? {
            Slot::PipeRead(reader, _) => reader.buffered(),
            Slot::Socket(socket) => socket.pending().unwrap_or(usize::from(socket.readiness().0)),
            Slot::Object(object, _) => object.pending().unwrap_or(usize::from(object.readiness().0)),
            Slot::File(_) | Slot::PipeWrite(..) | Slot::Std(_) => 0,
        })
    }

    pub fn readiness(&self, fd: usize) -> Result<(bool, bool, bool), FileError> {
        match self.cell(fd)?.as_ref() {
            Some(Slot::File(open)) => Ok((true, open.writable, false)),
            Some(Slot::PipeRead(reader, _)) => Ok((reader.ready(), false, reader.hangup())),
            Some(Slot::PipeWrite(writer, _)) => Ok((false, writer.ready(), writer.hangup())),
            Some(Slot::Socket(socket)) => Ok(socket.readiness()),
            Some(Slot::Std(_)) => Ok((true, true, false)),
            Some(Slot::Object(object, _)) => Ok(object.readiness()),
            None => Err(FileError::BadFd),
        }
    }

    /// Сколько дескрипторов осталось открытыми.
    ///
    /// Спрашивается при завершении программы — и на пути отказа тоже.
    /// Программа, забывшая закрыть файлы, ничем не отличается от снятой посреди
    /// чтения, и в журнале это видно.
    #[must_use]
    pub fn open_count(&self) -> usize {
        self.slots.iter().flatten().count()
    }
}

