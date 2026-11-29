//! Разбор ELF64 — ровно столько, сколько нужно, чтобы загрузить программу.
//!
//! # Что читается и что нет
//!
//! Читаются заголовок файла и таблица заголовков программы (`PT_LOAD`). Не
//! читаются: таблица секций (она нужна компоновщику, а не загрузчику), символы,
//! отладочная информация, динамические таблицы и релокации.
//!
//! Файл бывает двух видов. `ET_EXEC` собран под свой адрес, и кладётся туда.
//! `ET_DYN` — позиционно-независимая программа (ASLR, часть 2): собрана от
//! нуля, и ядро выбирает ей место само; все адреса сегментов и точка входа
//! сдвигаются на одно и то же число. Перемещения внутри образа ядро **не**
//! применяет — это делает стартовый код программы (`user_progs::start`), потому
//! что страницы образа читаются по обращению и при запуске их у ядра нет.
//! Программа, которой нужен динамический загрузчик (`PT_INTERP`), — программа
//! Linux (фаза 71b): ядро кладёт рядом её `ld-linux`. Своих динамических
//! программ у системы нет; на AArch64 такая программа отвергается.
//!
//! # Данные здесь недоверенные
//!
//! Файл прочитан с носителя, то есть пришёл из-за границы доверия. Любое поле
//! может быть любым, включая такие, от которых арифметика переполняется, а
//! срез выходит за буфер. Поэтому каждое смещение проверяется, а сложения —
//! `checked_*`: ошибка обязана стать [`ElfError`], а не отказом страницы внутри
//! ядра.

use core::fmt;

/// Сигнатура файла: `\x7FELF`.
const MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];

/// Класс: 64 бита.
const CLASS_64: u8 = 2;
/// Порядок байт: младший первым.
const DATA_LE: u8 = 1;
/// Тип файла: исполняемый по своему адресу.
const TYPE_EXEC: u16 = 2;
/// Тип файла: позиционно-независимый (у статической PIE — тоже он).
const TYPE_DYN: u16 = 3;

/// Машина, для которой собран файл.
#[cfg(target_arch = "x86_64")]
const MACHINE: u16 = 62;
#[cfg(target_arch = "aarch64")]
const MACHINE: u16 = 183;

/// Тип заголовка программы: загружаемый сегмент.
const PT_LOAD: u32 = 1;
/// Путь к динамическому загрузчику.
const PT_INTERP: u32 = 3;
/// Заметки: здесь ищется метка ABI GNU (фаза 71a).
const PT_NOTE: u32 = 4;
/// Где в памяти лежит сама таблица заголовков программы.
const PT_PHDR: u32 = 6;
/// Шаблон хранилища потока: `.tdata` и `.tbss` (фаза 57).
const PT_TLS: u32 = 7;
/// Тип заметки `NT_GNU_ABI_TAG` с именем `GNU`: «программа для Linux».
const NT_GNU_ABI_TAG: u32 = 1;

/// Биты `p_flags` program header'а. Порядок обратен привычному по `readelf`
/// написанию «RWX» и обратен конвенции [`boot_info`] — см. [`Segment::flags`].
const PF_X: u32 = 1;
const PF_W: u32 = 2;
const PF_R: u32 = 4;

/// Длина заголовка файла.
const EHDR_LEN: usize = 64;
/// Длина одного заголовка программы.
const PHDR_LEN: usize = 56;

/// Почему файл не удалось загрузить.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ElfError {
    /// Файл короче заголовка или обрезан на таблице сегментов.
    Truncated,
    /// Не ELF: сигнатура другая.
    NotElf,
    /// ELF, но не тот: 32 бита, big-endian, не исполняемый, чужая машина.
    Unsupported,
    /// Сегмент не помещается в окно, отведённое под программу.
    OutOfWindow,
    /// Заголовок сегмента противоречив: файловая часть длиннее памяти,
    /// смещение за концом файла, переполнение при сложении.
    BadSegment,
    /// Сегментов, которые нужно загрузить, в файле нет.
    NoSegments,
    /// Программе нужен динамический загрузчик, а его у системы нет.
    NeedsInterpreter,
}

impl fmt::Display for ElfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("the file is truncated"),
            Self::NotElf => f.write_str("not an ELF file"),
            Self::Unsupported => {
                f.write_str("not a 64-bit little-endian executable for this machine")
            }
            Self::OutOfWindow => f.write_str("a segment falls outside the program window"),
            Self::BadSegment => f.write_str("a program header contradicts itself"),
            Self::NoSegments => f.write_str("the file has no loadable segments"),
            Self::NeedsInterpreter => {
                f.write_str("the program asks for a dynamic loader, and this system has none")
            }
        }
    }
}

/// Есть ли в заметках `bytes[offset..offset + size]` метка ABI GNU. Заметки за
/// прочитанным началом файла не видны — тогда «нет»: у программ Linux метка
/// лежит в первых страницах, сразу за таблицей заголовков.
fn has_gnu_abi_tag(bytes: &[u8], offset: usize, size: usize) -> bool {
    let Some(end) = offset.checked_add(size) else {
        return false;
    };
    if end > bytes.len() {
        return false;
    }
    let mut at = offset;
    while at + 12 <= end {
        let namesz = u32(bytes, at) as usize;
        let descsz = u32(bytes, at + 4) as usize;
        let kind = u32(bytes, at + 8);
        let name = at + 12;
        let Some(desc) = name.checked_add(namesz.next_multiple_of(4)) else {
            return false;
        };
        if kind == NT_GNU_ABI_TAG && namesz == 4 && desc <= end && &bytes[name..name + 4] == b"GNU\0" {
            return true;
        }
        let Some(next) = desc.checked_add(descsz.next_multiple_of(4)) else {
            return false;
        };
        at = next;
    }
    false
}

/// Шаблон хранилища потока (`PT_TLS`) — то, что libc копирует в блок каждого
/// потока (фаза 57).
#[derive(Clone, Copy, Debug, Default)]
pub struct TlsTemplate {
    /// Где лежит начальное содержимое (`.tdata`) — уже со сдвигом образа.
    pub vaddr: usize,
    /// Сколько байт копировать.
    pub filesz: usize,
    /// Сколько занимает блок (`.tdata` и `.tbss`); за `filesz` — нули.
    pub memsz: usize,
    /// Выравнивание блока.
    pub align: usize,
}

/// Загружаемый сегмент в том виде, в каком он нужен загрузчику.
#[derive(Clone, Copy, Debug)]
pub struct Segment {
    /// Куда класть.
    pub vaddr: usize,
    /// Сколько занимает в памяти.
    pub memsz: usize,
    /// Что копировать: срез внутри файла.
    pub file_offset: usize,
    pub filesz: usize,
    /// Права в конвенции [`boot_info`]: `SEG_READ`, `SEG_WRITE`, `SEG_EXEC`.
    ///
    /// **Не** `p_flags` из файла, хотя разбираются они именно оттуда. Обе
    /// конвенции — по три бита, и обе называют их одинаковыми словами, но
    /// порядок битов у них обратный: в ELF `PF_X = 1`, а в `boot_info`
    /// `SEG_READ = 1`. Отдать наружу сырое число значило бы разложить сегмент
    /// «только чтение» исполняемым, а сегмент «чтение и запись» — исполняемым и
    /// записываемым одновременно. Перевод делает [`seg_flags`], и делает его
    /// один раз — здесь, на границе разбора.
    pub flags: u32,
}

/// Перевести `p_flags` в конвенцию [`boot_info`].
///
/// Тот же перевод делает загрузчик для сегментов ядра (`boot-uefi::elf`), и по
/// той же причине: две трёхбитные записи, называющие биты одинаковыми словами в
/// разном порядке, — это ошибка, которую не видно глазом и которую нечем
/// поймать, кроме проверки прав в момент отображения.
const fn seg_flags(p_flags: u32) -> u32 {
    let mut flags = 0;
    if p_flags & PF_R != 0 {
        flags |= boot_info::SEG_READ;
    }
    if p_flags & PF_W != 0 {
        flags |= boot_info::SEG_WRITE;
    }
    if p_flags & PF_X != 0 {
        flags |= boot_info::SEG_EXEC;
    }
    flags
}

/// Разобранный файл.
///
/// `bytes` — не весь файл, а его начало: заголовок и таблица сегментов (фаза
/// 54). Сами сегменты загрузчик не копирует, их страницы читаются по
/// обращению, поэтому здесь хранится только полная длина файла — по ней
/// проверяется, что каждый сегмент внутри него.
pub struct Image<'a> {
    bytes: &'a [u8],
    file_len: usize,
    pub entry: usize,
    /// Позиционно-независимая (`ET_DYN`): место ей выбирает ядро.
    pub position_independent: bool,
    /// Программа Linux (фаза 71a): с меткой ABI GNU в заметках или с
    /// динамическим загрузчиком. Ей нужен стек Linux (`argc`, `argv`, `envp`,
    /// `auxv`) и вход `syscall`. Так узнаёт программы Linux и FreeBSD — по
    /// «клейму» ELF, а не по пути: наши программы метки не несут.
    pub linux: bool,
    /// Смещение таблицы заголовков программы и её геометрия.
    phoff: usize,
    phentsize: usize,
    phnum: usize,
}

impl<'a> Image<'a> {
    /// Разобрать заголовок. `file_len` — длина всего файла; `bytes` может быть
    /// его началом.
    pub fn parse(bytes: &'a [u8], file_len: usize) -> Result<Self, ElfError> {
        if bytes.len() < EHDR_LEN {
            return Err(ElfError::Truncated);
        }
        if bytes[0..4] != MAGIC {
            return Err(ElfError::NotElf);
        }
        if bytes[4] != CLASS_64 || bytes[5] != DATA_LE {
            return Err(ElfError::Unsupported);
        }
        let kind = u16(bytes, 16);
        let machine = u16(bytes, 18);
        if (kind != TYPE_EXEC && kind != TYPE_DYN) || machine != MACHINE {
            return Err(ElfError::Unsupported);
        }

        let entry = u64(bytes, 24) as usize;
        let phoff = u64(bytes, 32) as usize;
        let phentsize = usize::from(u16(bytes, 54));
        let phnum = usize::from(u16(bytes, 56));

        // Размер записи проверяется, а не предполагается: разбирать таблицу с
        // чужим шагом — значит читать поля из середины соседних записей.
        if phentsize < PHDR_LEN {
            return Err(ElfError::Unsupported);
        }
        let table_len = phentsize.checked_mul(phnum).ok_or(ElfError::Truncated)?;
        let table_end = phoff.checked_add(table_len).ok_or(ElfError::Truncated)?;
        if table_end > bytes.len() {
            return Err(ElfError::Truncated);
        }

        let mut linux = false;
        for index in 0..phnum {
            let at = phoff + index * phentsize;
            match u32(bytes, at) {
                // Динамический загрузчик (фаза 71b) — признак программы Linux:
                // своих динамических программ у системы нет.
                PT_INTERP if cfg!(target_arch = "x86_64") => linux = true,
                PT_INTERP => return Err(ElfError::NeedsInterpreter),
                PT_NOTE => {
                    let offset = u64(bytes, at + 8) as usize;
                    let size = u64(bytes, at + 32) as usize;
                    linux |= has_gnu_abi_tag(bytes, offset, size);
                }
                // Программа с фиксированным адресом ниже окна программ —
                // статическая программа Linux (`0x400000`: Go, `fsnotifier`
                // Rider), даже без заметки ABI: родные собраны под окно
                // (`user.ld`). Ядро в верхней половине — нижние адреса ей
                // доступны (31.10.2026).
                // A static PIE of Linux (29.11: Codex, Rust with musl) has no
                // interpreter and no ABI note, but its first segment maps the
                // ELF header itself (file offset 0), usually with `PT_PHDR`
                // (codex, bwrap; ripgrep has no `PT_PHDR`). FossAi's own PIEs
                // (`user.ld`, and the OBSOS Servo build) start their first
                // segment at file offset 0x1000 and have no `PT_PHDR`. The
                // unwind table (`PT_GNU_EH_FRAME`) is NOT a sign: OBSOS keeps
                // it (30.11: taking it for Linux broke OBSOS). Without this
                // the kernel took Codex for a native program: no `auxv`, and
                // musl's self-relocation read address 0x2b8.
                PT_PHDR if cfg!(target_arch = "x86_64") && kind == TYPE_DYN => linux = true,
                PT_LOAD if cfg!(target_arch = "x86_64")
                    && kind == TYPE_DYN
                    && u64(bytes, at + 8) == 0
                    && u64(bytes, at + 32) != 0 =>
                {
                    linux = true;
                }
                PT_LOAD if cfg!(target_arch = "x86_64")
                    && kind == TYPE_EXEC
                    && (u64(bytes, at + 16) as usize) < super::WINDOW_BASE =>
                {
                    linux = true;
                }
                _ => {}
            }
        }

        Ok(Self {
            bytes,
            file_len,
            entry,
            position_independent: kind == TYPE_DYN,
            linux,
            phoff,
            phentsize,
            phnum,
        })
    }

    /// Адрес таблицы заголовков программы в памяти — без сдвига образа
    /// (`AT_PHDR` для программы Linux, фаза 71a). `PT_PHDR`, если он есть,
    /// иначе — сегмент, в файловую часть которого таблица попала.
    pub fn phdr_vaddr(&self) -> Option<usize> {
        let mut found = None;
        for index in 0..self.phnum {
            let at = self.phoff + index * self.phentsize;
            match u32(self.bytes, at) {
                PT_PHDR => return Some(u64(self.bytes, at + 16) as usize),
                PT_LOAD if found.is_none() => {
                    let offset = u64(self.bytes, at + 8) as usize;
                    let vaddr = u64(self.bytes, at + 16) as usize;
                    let filesz = u64(self.bytes, at + 32) as usize;
                    if offset <= self.phoff && self.phoff < offset.saturating_add(filesz) {
                        found = Some(vaddr + (self.phoff - offset));
                    }
                }
                _ => {}
            }
        }
        found
    }

    /// Где в файле лежит путь к динамическому загрузчику (`PT_INTERP`):
    /// смещение и длина с завершающим нулём. `None` — программа статическая.
    pub fn interp(&self) -> Option<(usize, usize)> {
        (0..self.phnum).map(|index| self.phoff + index * self.phentsize).find_map(|at| {
            (u32(self.bytes, at) == PT_INTERP).then(|| (u64(self.bytes, at + 8) as usize, u64(self.bytes, at + 32) as usize))
        })
    }

    /// Число заголовков программы и размер одного (`AT_PHNUM`, `AT_PHENT`).
    pub fn phdr_geometry(&self) -> (usize, usize) {
        (self.phnum, self.phentsize)
    }

    /// Охват образа: наименьший адрес и конец наибольшего сегмента — так, как
    /// их записал компоновщик. Нужен, чтобы выбрать место позиционно-независимой
    /// программе: образ целиком обязан лечь в окно.
    pub fn span(&self) -> Result<(usize, usize), ElfError> {
        let mut low = usize::MAX;
        let mut high = 0usize;
        for index in 0..self.phnum {
            let at = self.phoff + index * self.phentsize;
            if u32(self.bytes, at) != PT_LOAD {
                continue;
            }
            let vaddr = u64(self.bytes, at + 16) as usize;
            let memsz = u64(self.bytes, at + 40) as usize;
            if memsz == 0 {
                continue;
            }
            let end = vaddr.checked_add(memsz).ok_or(ElfError::BadSegment)?;
            low = low.min(vaddr);
            high = high.max(end);
        }
        if high == 0 {
            return Err(ElfError::NoSegments);
        }
        Ok((low, high))
    }

    /// Шаблон хранилища потока, если он у программы есть (фаза 57).
    ///
    /// Проверяется так же строго, как загружаемый сегмент, и по той же
    /// причине: libc будет копировать отсюда байты, и адрес, указывающий мимо
    /// образа, стал бы чтением чужой памяти от имени программы. Начальное
    /// содержимое обязано лежать внутри окна образа; выравнивание — степень
    /// двойки (ноль и единица значат «без выравнивания»).
    pub fn tls(&self, window: (usize, usize), bias: usize) -> Result<Option<TlsTemplate>, ElfError> {
        for index in 0..self.phnum {
            let at = self.phoff + index * self.phentsize;
            if u32(self.bytes, at) != PT_TLS {
                continue;
            }
            let vaddr = (u64(self.bytes, at + 16) as usize).checked_add(bias).ok_or(ElfError::OutOfWindow)?;
            let filesz = u64(self.bytes, at + 32) as usize;
            let memsz = u64(self.bytes, at + 40) as usize;
            let align = (u64(self.bytes, at + 48) as usize).max(1);
            if filesz > memsz || !align.is_power_of_two() {
                return Err(ElfError::BadSegment);
            }
            let end = vaddr.checked_add(filesz).ok_or(ElfError::BadSegment)?;
            if filesz > 0 && (vaddr < window.0 || end > window.1) {
                return Err(ElfError::OutOfWindow);
            }
            return Ok(Some(TlsTemplate { vaddr, filesz, memsz, align }));
        }
        Ok(None)
    }

    /// Перебрать загружаемые сегменты.
    ///
    /// `window` — диапазон адресов, в который программе разрешено попадать.
    /// Проверка здесь, а не у вызывающего: сегмент, вылезший за окно, — это
    /// запись мимо отведённой памяти, и обнаружить её надо до записи.
    ///
    /// `bias` прибавляется к адресу каждого сегмента **до** проверки окна: у
    /// позиционно-независимой программы это выбранное ядром место, у обычной —
    /// ноль.
    pub fn segments(
        &self,
        window: (usize, usize),
        bias: usize,
    ) -> impl Iterator<Item = Result<Segment, ElfError>> + '_ {
        (0..self.phnum).filter_map(move |index| {
            let at = self.phoff + index * self.phentsize;
            let bytes = self.bytes;
            if u32(bytes, at) != PT_LOAD {
                return None;
            }

            let flags = u32(bytes, at + 4);
            let file_offset = u64(bytes, at + 8) as usize;
            let Some(vaddr) = (u64(bytes, at + 16) as usize).checked_add(bias) else {
                return Some(Err(ElfError::OutOfWindow));
            };
            let filesz = u64(bytes, at + 32) as usize;
            let memsz = u64(bytes, at + 40) as usize;

            // Пустой сегмент — законная запись (например, `.bss` нулевой
            // длины), и пропускать его надо тихо.
            if memsz == 0 {
                return None;
            }
            if filesz > memsz {
                return Some(Err(ElfError::BadSegment));
            }
            let Some(file_end) = file_offset.checked_add(filesz) else {
                return Some(Err(ElfError::BadSegment));
            };
            // Сравнение с длиной файла, а не с прочитанным: прочитаны только
            // заголовки, а сегменты придут по обращению.
            if file_end > self.file_len {
                return Some(Err(ElfError::BadSegment));
            }
            let Some(mem_end) = vaddr.checked_add(memsz) else {
                return Some(Err(ElfError::BadSegment));
            };
            if vaddr < window.0 || mem_end > window.1 {
                return Some(Err(ElfError::OutOfWindow));
            }

            Some(Ok(Segment {
                vaddr,
                memsz,
                file_offset,
                filesz,
                flags: seg_flags(flags),
            }))
        })
    }

}

fn u16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn u64(bytes: &[u8], at: usize) -> u64 {
    let mut value = [0u8; 8];
    value.copy_from_slice(&bytes[at..at + 8]);
    u64::from_le_bytes(value)
}
