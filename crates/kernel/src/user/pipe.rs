//! Канал: байты, которые одна задача пишет, а другая читает.
//!
//! # Зачем он понадобился
//!
//! Из фазы 38. Сеанс SSH там появился, а запускать в нём было нечего: вывод
//! программы уходит в окно оболочки, и перехватить его было нечем. Поэтому
//! `sshd` носил внутри себя собственные `ls` и `cat` — со своей проверкой прав,
//! второй в системе. Две проверки прав расходятся; расходятся молча; и та,
//! которая слабее, становится дырой. Канал убирает не неудобство, а вторую
//! проверку: программа запускается **от имени вошедшего**, права спрашивает
//! ядро, а `sshd` остаётся тем, чем должен быть, — трубой между сетью и
//! программой.
//!
//! # Устройство
//!
//! Кольцевой буфер на [`CAPACITY`] байт под замком, и два конца — [`Reader`] и
//! [`Writer`]. Концы считаются: канал знает, сколько живых читателей и сколько
//! писателей у него осталось, и именно на этом стоит признак конца:
//!
//! * чтение из пустого канала, у которого **нет живых писателей**, — это ноль,
//!   то есть конец файла. Пока писатель жив, ноль вернуть нельзя: это соврало
//!   бы, что данных больше не будет.
//! * запись в канал, у которого **нет живых читателей**, — это [`PipeError::Broken`].
//!   Писать в никуда молча значит потерять вывод и не узнать об этом.
//!
//! Отсюда правило, которое приходится знать всякому, кто каналами пользуется:
//! **свой конец надо закрыть**. Тот, кто отдал конец запущенной задаче и держит
//! копию у себя, никогда не увидит конца файла — он сам и есть тот живой
//! писатель, которого ждут. Это не наша особенность, это устройство каналов
//! вообще; в Unix на этом спотыкаются с семидесятых.
//!
//! # Ожидание
//!
//! Через [`sched::block_on_lock`] — тот же механизм, что у замков ядра: задача
//! выходит из очереди и возвращается, когда её разбудят. Адресом ожидания
//! служит адрес самого канала в куче. Цикла с уступкой здесь нет намеренно:
//! программа, ждущая ввода, не должна занимать процессор — ровно та же причина,
//! по которой чтение с терминала устроено сном, а не опросом.

use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::sched;
use crate::sync::SpinLock;

/// Сколько байт помещается в канал.
///
/// Страница. Больше не нужно: канал — это темп, а не хранилище, и писатель,
/// заполнивший его, обязан подождать читателя. Меньше — заметно: вывод `ls` у
/// большого каталога уходил бы десятками пробуждений.
pub const CAPACITY: usize = 4096;

/// Up to how many bytes the ring grows when a writer has more than fits
/// (18.12): 64 KiB, the pipe size of Linux. bash 5.2 writes a here-string or
/// here-document shorter than its build-time pipe size (65536 on Linux)
/// into a pipe *before* anybody reads it; with 4 KiB that write never ended
/// (`ai-agents`: `done <<< "$help"` of a 5+ KiB `claude --help` hung the
/// check forever). The ring starts at [`CAPACITY`], so idle pipes stay small.
pub const MAX_CAPACITY: usize = 65536;

/// Почему не получилось.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PipeError {
    /// Читателей не осталось: писать некому.
    Broken,
    /// Прямо сейчас данных нет (или нет места), а ждать не просили.
    WouldBlock,
    /// Не хватило памяти на буфер канала.
    OutOfMemory,
}

/// Внутренность канала: кольцо и счётчики концов.
struct Inner {
    bytes: Vec<u8>,
    /// Откуда читать.
    head: usize,
    /// Сколько байт лежит.
    len: usize,
    readers: usize,
    writers: usize,
}

impl Inner {
    fn free(&self) -> usize {
        self.bytes.len() - self.len
    }

    /// The ring size a write of `want` more bytes would like (a power of two
    /// up to [`MAX_CAPACITY`]); `None` - it fits now or cannot grow.
    fn wanted_size(&self, want: usize) -> Option<usize> {
        let size = self.bytes.len();
        if self.free() >= want || size >= MAX_CAPACITY {
            return None;
        }
        Some((self.len + want).next_power_of_two().clamp(size * 2, MAX_CAPACITY))
    }

    /// Move the bytes into the larger `fresh` ring (from its start); the old
    /// ring is returned to be freed outside the lock.
    fn grow(&mut self, mut fresh: Vec<u8>) -> Vec<u8> {
        if fresh.len() <= self.bytes.len() {
            return fresh;
        }
        let size = self.bytes.len();
        for (offset, slot) in fresh[..self.len].iter_mut().enumerate() {
            *slot = self.bytes[(self.head + offset) % size];
        }
        self.head = 0;
        core::mem::swap(&mut self.bytes, &mut fresh);
        fresh
    }

    fn push(&mut self, data: &[u8]) -> usize {
        let size = self.bytes.len();
        let take = data.len().min(self.free());
        let start = (self.head + self.len) % size;
        for (offset, byte) in data[..take].iter().enumerate() {
            self.bytes[(start + offset) % size] = *byte;
        }
        self.len += take;
        take
    }

    fn pop(&mut self, buffer: &mut [u8]) -> usize {
        let size = self.bytes.len();
        let take = buffer.len().min(self.len);
        for (offset, slot) in buffer[..take].iter_mut().enumerate() {
            *slot = self.bytes[(self.head + offset) % size];
        }
        self.head = (self.head + take) % size;
        self.len -= take;
        take
    }
}

/// Сам канал. Наружу не выдаётся: снаружи бывают только его концы.
pub struct Pipe {
    inner: SpinLock<Inner>,
}

/// Завести канал. Возвращает его концы: читающий и пишущий.
pub fn create() -> Result<(Reader, Writer), PipeError> {
    let mut bytes = Vec::new();
    // `try_reserve_exact`, а не `vec![0; CAPACITY]`: канал заводит программа,
    // то есть третье кольцо, и нехватка памяти здесь — обычный отказ, а не
    // повод останавливать машину.
    bytes.try_reserve_exact(CAPACITY).map_err(|_| PipeError::OutOfMemory)?;
    bytes.resize(CAPACITY, 0);

    let pipe = Arc::new(Pipe {
        inner: SpinLock::new(Inner { bytes, head: 0, len: 0, readers: 1, writers: 1 }),
    });
    Ok((Reader { pipe: Arc::clone(&pipe) }, Writer { pipe }))
}

/// Адрес, по которому спят ожидающие этот канал.
fn channel(pipe: &Arc<Pipe>) -> usize {
    Arc::as_ptr(pipe) as usize
}

/// Читающий конец канала.
pub struct Reader {
    pipe: Arc<Pipe>,
}

impl Reader {
    /// Кто это (для `epoll`: тот же ли канал под номером).
    #[must_use]
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.pipe) as usize
    }

    /// Прочитать байты. Ноль означает конец: писателей больше нет.
    ///
    /// `blocking` — ждать ли данных. Ждут программы, читающие свой стандартный
    /// ввод; не ждёт тот, кто обслуживает ещё что-нибудь, кроме этого канала, —
    /// например `sshd`, у которого рядом сокет.
    pub fn read(&self, buffer: &mut [u8], blocking: bool) -> Result<usize, PipeError> {
        loop {
            {
                let mut inner = self.pipe.inner.lock();
                if inner.len > 0 {
                    // The bytes go to `buffer` - a program's memory - only
                    // after the spin lock is released, through a stack chunk
                    // (G2, 21.11.2026): a sibling thread's `fork` can make
                    // that page copy-on-write again at any moment, and a
                    // write fault under a spin lock cannot be resolved
                    // (forkpoll: "kernel write fault ... a spin lock is held"
                    // in `Reader::read`, then a kernel panic).
                    const CHUNK: usize = 1024;
                    let mut chunk = [0u8; CHUNK];
                    let mut read = 0;
                    loop {
                        let room = (buffer.len() - read).min(CHUNK);
                        let take = inner.pop(&mut chunk[..room]);
                        drop(inner);
                        buffer[read..read + take].copy_from_slice(&chunk[..take]);
                        read += take;
                        if take == 0 || read == buffer.len() {
                            break;
                        }
                        inner = self.pipe.inner.lock();
                        if inner.len == 0 {
                            drop(inner);
                            break;
                        }
                    }
                    // Разбудить писателя: в канале освободилось место.
                    sched::wake_lock(channel(&self.pipe));
                    // И тем, кто ждёт `poll` (фаза 65a).
                    crate::io_events::notify();
                    return Ok(read);
                }
                if inner.writers == 0 {
                    return Ok(0);
                }
            }
            if !blocking {
                return Err(PipeError::WouldBlock);
            }
            let pipe = Arc::clone(&self.pipe);
            sched::block_on_lock(channel(&self.pipe), move || {
                let inner = pipe.inner.lock();
                inner.len > 0 || inner.writers == 0
            });
        }
    }

    /// Есть ли что читать прямо сейчас (или уже наступил конец).
    #[must_use]
    pub fn ready(&self) -> bool {
        let inner = self.pipe.inner.lock();
        inner.len > 0 || inner.writers == 0
    }

    /// Закрыт ли другой конец: писателей больше нет.
    ///
    /// Отличается от [`Reader::ready`] тем, что не считает готовностью
    /// непрочитанные байты: спрашивает это `SYS_POLL`, которому надо сказать
    /// «труба кончилась» отдельно от «в трубе что-то есть». Оба утверждения
    /// бывают истинны разом — писатель ушёл, оставив данные, — и программа,
    /// которой сообщили только второе, дочитает их и снова уснёт.
    #[must_use]
    pub fn hangup(&self) -> bool {
        self.pipe.inner.lock().writers == 0
    }

    /// Есть ли в канале непрочитанные байты.
    #[must_use]
    pub fn has_data(&self) -> bool {
        self.pipe.inner.lock().len > 0
    }

    /// Сколько непрочитанных байт в канале (`FIONREAD`).
    #[must_use]
    pub fn buffered(&self) -> usize {
        self.pipe.inner.lock().len
    }

    /// `(адрес, читателей, писателей)` — для журнала.
    #[must_use]
    pub fn state(&self) -> (usize, usize, usize) {
        let inner = self.pipe.inner.lock();
        (channel(&self.pipe), inner.readers, inner.writers)
    }
}

impl Clone for Reader {
    fn clone(&self) -> Self {
        self.pipe.inner.lock().readers += 1;
        Self { pipe: Arc::clone(&self.pipe) }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        {
            let mut inner = self.pipe.inner.lock();
            inner.readers -= 1;
        }
        // Писатель, ждущий места, обязан узнать, что ждать больше некого:
        // иначе он спит до конца работы системы.
        sched::wake_lock(channel(&self.pipe));
        // И тем, кто ждёт `poll` (фаза 65a).
        crate::io_events::notify();
    }
}

/// Пишущий конец канала.
pub struct Writer {
    pipe: Arc<Pipe>,
}

impl Writer {
    /// Кто это (для `epoll`); пишущий конец отличается от читающего.
    #[must_use]
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.pipe) as usize + 1
    }

    /// Записать байты. Возвращает, сколько уместилось.
    ///
    /// Частичная запись законна и является нормой у полного канала: писатель
    /// обязан смотреть на возвращённое число, как это делает `write` в Unix.
    pub fn write(&self, data: &[u8], blocking: bool) -> Result<usize, PipeError> {
        if data.is_empty() {
            return Ok(0);
        }
        // One try to grow the ring per call: a failed allocation leaves the
        // pipe as it is (a full pipe waits for its reader, as before).
        let mut grow_tried = false;
        loop {
            {
                let mut inner = self.pipe.inner.lock();
                if inner.readers == 0 {
                    return Err(PipeError::Broken);
                }
                let grow = if grow_tried { None } else { inner.wanted_size(data.len()) };
                if let Some(size) = grow {
                    grow_tried = true;
                    // The allocation goes outside the spin lock.
                    drop(inner);
                    let mut fresh = Vec::new();
                    if fresh.try_reserve_exact(size).is_ok() {
                        fresh.resize(size, 0);
                        let old = self.pipe.inner.lock().grow(fresh);
                        drop(old);
                    }
                    continue;
                }
                if inner.free() > 0 {
                    let written = inner.push(data);
                    drop(inner);
                    sched::wake_lock(channel(&self.pipe));
                    // И тем, кто ждёт `poll` (фаза 65a).
                    crate::io_events::notify();
                    return Ok(written);
                }
            }
            if !blocking {
                return Err(PipeError::WouldBlock);
            }
            let pipe = Arc::clone(&self.pipe);
            sched::block_on_lock(channel(&self.pipe), move || {
                let inner = pipe.inner.lock();
                inner.free() > 0 || inner.readers == 0
            });
        }
    }

    /// Есть ли куда писать прямо сейчас — или писать уже некому.
    ///
    /// Один ответ на оба случая, как и у [`Reader::ready`], и по той же
    /// причине: спрашивает это тот, кто решает, засыпать ли, а засыпать нельзя
    /// ни при свободном месте, ни при исчезнувшем читателе. Что именно из двух
    /// случилось, спрашивающий узнаёт попыткой записи — она отвечает
    /// [`PipeError::Broken`].
    #[must_use]
    pub fn ready(&self) -> bool {
        let inner = self.pipe.inner.lock();
        inner.free() > 0 || inner.readers == 0
    }

    /// Не осталось ли читателей: писать некому.
    #[must_use]
    pub fn hangup(&self) -> bool {
        self.pipe.inner.lock().readers == 0
    }

    /// `(адрес, читателей, писателей)` — для журнала.
    #[must_use]
    pub fn state(&self) -> (usize, usize, usize) {
        let inner = self.pipe.inner.lock();
        (channel(&self.pipe), inner.readers, inner.writers)
    }
}

impl Clone for Writer {
    fn clone(&self) -> Self {
        self.pipe.inner.lock().writers += 1;
        Self { pipe: Arc::clone(&self.pipe) }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        {
            let mut inner = self.pipe.inner.lock();
            inner.writers -= 1;
        }
        // Читатель, ждущий данных, обязан узнать о конце файла. Без этого
        // пробуждения программа, читающая пустой канал последнего писателя,
        // спит вечно, а выглядит это как зависшая команда.
        sched::wake_lock(channel(&self.pipe));
        // И тем, кто ждёт `poll` (фаза 65a).
        crate::io_events::notify();
    }
}
