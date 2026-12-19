//! Чтение образа ядра с системного раздела (ESP).
//!
//! Ядро лежит отдельным файлом в корне того же тома, с которого прошивка
//! запустила сам загрузчик; том открывается в [`crate::volume`].

use alloc::vec::Vec;

use slots::Slot;
use uefi::{CStr16, cstr16};

use crate::Aborted;
use crate::volume::BootVolume;

/// Путь к ядру относительно корня тома. Ведущий `\` делает путь абсолютным
/// внутри тома — то же самое, что открыть `kernel.elf` в корневом каталоге,
/// но однозначно читается.
const KERNEL_PATH: &CStr16 = cstr16!("\\kernel.elf");

/// Ядра слотов. Отдельные файлы, а не один переименовываемый: переименование
/// посреди обновления оставило бы том без ядра вовсе.
const KERNEL_A: &CStr16 = cstr16!("\\kernel-a.elf");
const KERNEL_B: &CStr16 = cstr16!("\\kernel-b.elf");

/// Путь к ядру выбранного слота.
///
/// `None` вместо слота означает систему без слотов — живой носитель или
/// установку прежним установщиком.
#[must_use]
pub const fn path_for(slot: Option<Slot>) -> &'static CStr16 {
    match slot {
        Some(Slot::A) => KERNEL_A,
        Some(Slot::B) => KERNEL_B,
        None => KERNEL_PATH,
    }
}

/// Больше этого файл ядра быть не должен: 256 МиБ — заведомо абсурдный размер,
/// и упереться в него можно только при повреждённой файловой системе. Проверка
/// нужна, чтобы не пытаться выделить пул на мусорный `file_size`.
const MAX_KERNEL_SIZE: u64 = 256 * 1024 * 1024;

/// Читает из `\kernel.elf` то, что нужно загрузке, в память, выделенную пулом
/// boot services: заголовок, заголовки программ и файл до конца последнего
/// `PT_LOAD`/`PT_DYNAMIC` (18.12). Отладочные секции лежат за ними и
/// загрузчику не нужны, а у отладочной сборки это 150 из 170 МБ файла: машина
/// сценария `filemap-big` (256 МиБ) не могла выделить пул под весь файл
/// («memory allocation of 177237648 bytes failed»). Заголовок не разобрался -
/// читается файл целиком, и разбирается он потом как раньше ([`crate::elf`]).
///
/// Буфер возвращается как `Vec<u8>`: он нужен только на время разбора ELF и
/// должен быть освобождён до снятия карты памяти, чтобы не занимать место в
/// карте, которую увидит ядро.
pub fn read(volume: &mut BootVolume, path: &CStr16) -> Result<Vec<u8>, Aborted> {
    let Some((mut file, size)) = volume.open_bulk(path)? else {
        println!("  [fs ] {path} not found on the boot volume");
        println!("  [fs ] put the kernel ELF in the ESP root under exactly that name");
        return Err(Aborted);
    };

    if size == 0 {
        println!("  [fs ] {path} is empty");
        return Err(Aborted);
    }
    if size > MAX_KERNEL_SIZE {
        println!("  [fs ] {path} claims {size} bytes, refusing (limit {MAX_KERNEL_SIZE})");
        return Err(Aborted);
    }

    // `size` уже проверен на MAX_KERNEL_SIZE, поэтому usize-каст безопасен даже
    // на 32-битной прошивке (которую мы, впрочем, не поддерживаем).
    let size = size as usize;
    let mut buffer: Vec<u8> = Vec::new();
    // Заголовок ELF (64 байта), потом заголовки программ.
    fill(volume, &mut file, &mut buffer, size.min(64), size)?;
    let headers = program_headers_end(&buffer).map_or(size, |end| end.min(size));
    fill(volume, &mut file, &mut buffer, headers, size)?;
    let wanted = loadable_end(&buffer).map_or(size, |end| end.min(size));
    fill(volume, &mut file, &mut buffer, wanted, size)?;

    if buffer.len() < size {
        println!("  [fs ] {path}: {} of {size} bytes read into the firmware pool (up to the end of the loadable segments)", buffer.len());
    } else {
        println!("  [fs ] {path}: {size} bytes read into the firmware pool");
    }

    Ok(buffer)
}

/// Дочитать файл в `buffer` до `want` байт (из `size`).
fn fill(volume: &mut BootVolume, file: &mut crate::volume::Bulk, buffer: &mut Vec<u8>, want: usize, size: usize) -> Result<(), Aborted> {
    if want <= buffer.len() {
        return Ok(());
    }
    let mut filled = buffer.len();
    buffer.resize(want, 0);
    // EFI_FILE_PROTOCOL.Read имеет право вернуть меньше запрошенного, поэтому
    // читаем в цикле, а не одним вызовом.
    while filled < want {
        let end = want.min(filled + crate::READ_CHUNK);
        match volume.read_bulk(file, &mut buffer[filled..end]) {
            Ok(0) => {
                println!("  [fs ] short read: {filled} of {size} bytes before end of file");
                return Err(Aborted);
            }
            Ok(n) => {
                filled += n;
                crate::splash::reading(false, filled, want);
            }
            Err(err) => {
                println!("  [fs ] read error at offset {filled} ({err:?})");
                return Err(Aborted);
            }
        }
    }
    Ok(())
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(bytes: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?)).ok()
}

/// Конец таблицы заголовков программ ELF64 (little-endian); `None` - не он.
fn program_headers_end(header: &[u8]) -> Option<usize> {
    // ELFCLASS64, ELFDATA2LSB.
    if header.get(..4)? != b"\x7fELF" || *header.get(4)? != 2 || *header.get(5)? != 1 {
        return None;
    }
    let phoff = u64_at(header, 32)?;
    let phentsize = u16_at(header, 54)?;
    let phnum = u16_at(header, 56)?;
    if phentsize < 56 {
        return None;
    }
    phoff.checked_add(phentsize.checked_mul(phnum)?)
}

/// Конец последнего `PT_LOAD`/`PT_DYNAMIC` в файле; `None` - не разобрать.
fn loadable_end(image: &[u8]) -> Option<usize> {
    const PT_LOAD: u32 = 1;
    const PT_DYNAMIC: u32 = 2;
    let headers = program_headers_end(image)?;
    let phoff = u64_at(image, 32)?;
    let phentsize = u16_at(image, 54)?;
    let mut end = headers;
    let mut at = phoff;
    while at < headers {
        let ty = u32_at(image, at)?;
        if ty == PT_LOAD || ty == PT_DYNAMIC {
            let offset = u64_at(image, at + 8)?;
            let filesz = u64_at(image, at + 32)?;
            end = end.max(offset.checked_add(filesz)?);
        }
        at += phentsize;
    }
    Some(end)
}
