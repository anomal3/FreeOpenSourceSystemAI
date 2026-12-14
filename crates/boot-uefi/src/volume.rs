//! Том, с которого прошивка запустила загрузчик.
//!
//! Том находится по loaded image, а не перебором всех носителей: на машине с
//! несколькими ESP так гарантированно берутся ядро и образ ФС «из того же
//! комплекта», что и сам загрузчик.
//!
//! Открывается один раз на всю загрузку и закрывается до `ExitBootServices`:
//! после выхода протоколы прошивки недействительны, а держать открытый хендл
//! дольше, чем нужно, незачем.

use uefi::boot::{self, ScopedProtocol};
use uefi::proto::media::file::{
    Directory, File, FileAttribute, FileInfo, FileMode, FileType, RegularFile,
};
use uefi::proto::media::fs::SimpleFileSystem;
use uefi::{CStr16, Status};

use crate::Aborted;

/// Открытый корень загрузочного тома.
pub struct BootVolume {
    /// Корень тома. Объявлен раньше протокола намеренно: поля структуры
    /// уничтожаются в порядке объявления, и хендл каталога обязан закрыться до
    /// того, как будет закрыт сам `SimpleFileSystem`.
    root: Directory,
    /// Держится только ради `Drop`: пока протокол открыт, хендлы файлов живы.
    _fs: ScopedProtocol<SimpleFileSystem>,
    /// The ISO 9660 tree of the release medium (07.12): `None` = not looked for
    /// yet, `Some(None)` = there is none. See [`BootVolume::open_bulk`].
    iso: Option<Option<crate::isovol::IsoVolume>>,
}

impl BootVolume {
    /// Открывает том, с которого стартовал загрузчик.
    pub fn open() -> Result<Self, Aborted> {
        let image_handle = boot::image_handle();

        let mut fs = match boot::get_image_file_system(image_handle) {
            Ok(fs) => fs,
            Err(err) => {
                println!("  [fs ] cannot reach the volume this loader was started from ({err:?})");
                println!("  [fs ] the firmware exposes no SimpleFileSystem on the boot device");
                return Err(Aborted);
            }
        };

        let root = match fs.open_volume() {
            Ok(root) => root,
            Err(err) => {
                println!("  [fs ] cannot open the volume root ({err:?})");
                return Err(Aborted);
            }
        };

        Ok(Self { root, _fs: fs, iso: None })
    }

    /// Открывает обычный файл в корне тома на чтение.
    ///
    /// `Ok(None)` означает ровно одно: файла с таким именем на томе нет. Это
    /// отличается от ошибки открытия — вызывающий сам решает, обязателен ли
    /// файл (ядро) или нет (образ ФС).
    pub fn open_regular(&mut self, path: &CStr16) -> Result<Option<RegularFile>, Aborted> {
        let handle = match self.root.open(path, FileMode::Read, FileAttribute::empty()) {
            Ok(handle) => handle,
            Err(err) if err.status() == Status::NOT_FOUND => return Ok(None),
            Err(err) => {
                println!("  [fs ] cannot open {path} ({err:?})");
                return Err(Aborted);
            }
        };

        match handle.into_type() {
            Ok(FileType::Regular(file)) => Ok(Some(file)),
            Ok(FileType::Dir(_)) => {
                println!("  [fs ] {path} is a directory, not a file");
                Err(Aborted)
            }
            Err(err) => {
                println!("  [fs ] cannot classify {path} ({err:?})");
                Err(Aborted)
            }
        }
    }

    /// Открывает существующий файл на чтение **и запись**.
    ///
    /// Создавать ничего не умеет намеренно: единственный файл, который
    /// загрузчик правит, — запись о слотах, и создаёт её установщик. Загрузчик,
    /// умеющий её завести, однажды завёл бы её на томе, где её нет, — то есть
    /// объявил бы слоты там, где их не существует.
    ///
    /// `Ok(None)` — файла нет; это обычное состояние живого носителя.
    pub fn open_read_write(&mut self, path: &CStr16) -> Result<Option<RegularFile>, Aborted> {
        let handle = match self.root.open(path, FileMode::ReadWrite, FileAttribute::empty()) {
            Ok(handle) => handle,
            Err(err) if err.status() == Status::NOT_FOUND => return Ok(None),
            Err(err) => {
                // Том мог быть открыт прошивкой только на чтение — на ISO это
                // штатное состояние, а не поломка. Сказать надо, отказываться —
                // нет: слоты на таком носителе просто не работают.
                println!("  [fs ] cannot open {path} for writing ({err:?})");
                return Ok(None);
            }
        };

        match handle.into_type() {
            Ok(FileType::Regular(file)) => Ok(Some(file)),
            Ok(FileType::Dir(_)) => {
                println!("  [fs ] {path} is a directory, not a file");
                Err(Aborted)
            }
            Err(err) => {
                println!("  [fs ] cannot classify {path} ({err:?})");
                Err(Aborted)
            }
        }
    }
}

/// A big file of the boot medium: on the ESP, or (single release ISO, 07.12) in
/// the ISO 9660 tree of the same medium.
pub enum Bulk {
    Esp(RegularFile),
    Iso { path: &'static str, pos: u64 },
}

/// Where the kernel and the initrd are in the ISO tree when the ESP has none.
fn iso_alias(path: &CStr16) -> Option<&'static str> {
    let name = alloc::format!("{path}");
    match name.to_ascii_lowercase().as_str() {
        "\\kernel.elf" => Some("FREEOS/KERNEL.ELF"),
        "\\initrd.img" => Some("FREEOS/INITRD.IMG"),
        _ => None,
    }
}

impl BootVolume {
    /// Opens a big file (kernel, initrd): the ESP first, then the ISO tree.
    /// Returns the file and its size.
    pub fn open_bulk(&mut self, path: &CStr16) -> Result<Option<(Bulk, u64)>, Aborted> {
        if let Some(mut file) = self.open_regular(path)? {
            let size = size_of(&mut file, path)?;
            return Ok(Some((Bulk::Esp(file), size)));
        }
        let Some(alias) = iso_alias(path) else { return Ok(None) };
        // The ISO written **as files** (Rufus in "ISO image" mode, 14.12, the
        // Sony VAIO): no ISO 9660 volume, but the ISO tree is copied onto the
        // stick's FAT32 - `\FREEOS\KERNEL.ELF` and `\FREEOS\INITRD.IMG`
        // lie on this very volume, uncompressed. Taken from there.
        let fat_path = match alias {
            "FREEOS/KERNEL.ELF" => uefi::cstr16!("\\FREEOS\\KERNEL.ELF"),
            _ => uefi::cstr16!("\\FREEOS\\INITRD.IMG"),
        };
        if let Some(mut file) = self.open_regular(fat_path)? {
            let size = size_of(&mut file, fat_path)?;
            println!("  [fs ] {path}: not on the ESP, taking {fat_path} from the boot volume (the ISO was written as files)");
            return Ok(Some((Bulk::Esp(file), size)));
        }
        if self.iso.is_none() {
            let build = self.build_number();
            let found = crate::isovol::find(build);
            if found.is_none() {
                println!("  [iso] no FOSSAI ISO 9660 volume among the block devices");
                // Nothing to boot from at all: say what most likely happened.
                written_as_files_note();
            }
            self.iso = Some(found);
        }
        let Some(Some(iso)) = self.iso.as_mut() else { return Ok(None) };
        let Some(size) = iso.size_of(alias) else { return Ok(None) };
        println!("  [fs ] {path}: not on the ESP, taking {alias} from the ISO tree ({})", iso.application());
        Ok(Some((Bulk::Iso { path: alias, pos: 0 }, size)))
    }

    /// Reads the next bytes of a big file; 0 = end of file.
    pub fn read_bulk(&mut self, file: &mut Bulk, buf: &mut [u8]) -> Result<usize, Aborted> {
        match file {
            Bulk::Esp(file) => file.read(buf).map_err(|err| {
                println!("  [fs ] read error ({err:?})");
                Aborted
            }),
            Bulk::Iso { path, pos } => {
                let Some(Some(iso)) = self.iso.as_mut() else { return Err(Aborted) };
                // 4 MiB per call: the reader joins sector tails itself.
                let take = buf.len().min(4 * 1024 * 1024);
                let read = iso.read_at(path, *pos, &mut buf[..take]).map_err(|err| {
                    println!("  [iso] read error at {} of {path} ({err:?})", *pos);
                    Aborted
                })?;
                *pos += read as u64;
                Ok(read)
            }
        }
    }

    /// The build number in `\FREEOS\BUILD` of the ESP.
    fn build_number(&mut self) -> Option<u32> {
        let mut file = self.open_regular(uefi::cstr16!("\\FREEOS\\BUILD")).ok()??;
        let mut buffer = [0u8; 16];
        let read = file.read(&mut buffer).ok()?;
        core::str::from_utf8(&buffer[..read]).ok()?.trim().parse().ok()
    }
}

/// Set when the medium has neither the kernel on the ESP / boot volume nor an
/// ISO 9660 tree (14.12): `main` returns `NOT_FOUND`, and the installer's
/// start window shows the advice about Rufus' DD mode.
pub static NO_SYSTEM: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// The advice on the screen when there is no system on the medium (14.12).
/// The firmware console may lack Cyrillic, so English comes first; the start
/// window says it in Russian with its own font.
fn written_as_files_note() {
    NO_SYSTEM.store(true, core::sync::atomic::Ordering::Relaxed);
    println!("");
    println!("  !! The image seems to be written as files (Rufus in ISO mode?).");
    println!("  !! Write the ISO in DD mode (Rufus: \"Write in DD Image mode\") or use Ventoy.");
    // Not `println!`: a console without Cyrillic glyphs answers with a
    // warning, which `println!` turns into a panic. Errors ignored here.
    let _ = uefi::system::with_stdout(|out| {
        use core::fmt::Write as _;
        let _ = out.write_str("  !! Образ записан как файлы (Rufus в режиме ISO?). Запишите ISO в режиме DD\r\n");
        let _ = out.write_str("  !! (Rufus: «Записать в режиме DD-образ») или используйте Ventoy.\r\n");
    });
}

/// Размер файла по данным файловой системы.
///
/// Спрашивается у ФС, а не угадывается: размер образа заранее неизвестен, а
/// читать «до конца файла» через `EFI_FILE_PROTOCOL` без предварительно
/// выделенного буфера всё равно нельзя.
pub fn size_of(file: &mut RegularFile, path: &CStr16) -> Result<u64, Aborted> {
    match file.get_boxed_info::<FileInfo>() {
        Ok(info) => Ok(info.file_size()),
        Err(err) => {
            println!("  [fs ] cannot stat {path} ({err:?})");
            Err(Aborted)
        }
    }
}
