//! Каталог драйверов: какой пакет обслуживает устройство, которого ядро не
//! знает (веха «драйверы по VID:PID», часть Д4).
//!
//! # Что лежит на сервере
//!
//! ```text
//!   drivers      — текст: какое устройство каким пакетом, для какой архитектуры
//!   drivers.sig  — подпись каталога, одной строкой, как у index.sig
//!   <пакет>-<версия>-<арх>.fpk — сами пакеты-драйверы
//! ```
//!
//! Рядом с индексом обновлений, в том же каталоге репозитория, а не
//! подкаталогом: у ассетов релиза на GitHub путей нет, только имена, и
//! подкаталог закрыл бы каталогу запасной канал.
//!
//! # Почему отдельный файл, а не записи в индексе обновлений
//!
//! Индекс говорит «вот какая система предлагается сейчас», по записи на
//! архитектуру, и его читает `sysupdate check` на каждой машине. Драйверов
//! будет много больше, чем архитектур, и нужны они машине, у которой есть
//! соответствующее устройство, — то есть почти никому из тех, кто спрашивает
//! про обновление. Два вопроса, два файла.
//!
//! # Подпись и её приставка
//!
//! Подписан весь файл, Ed25519 по SHA-256 с приставкой [`DOMAIN`], ключами из
//! `/os-keys`. Приставка своя, не как у индекса: иначе подпись индекса
//! обновлений годилась бы как подпись каталога драйверов, если бы кто-то
//! выложил индекс под именем `drivers`. Оба разбора такой файл отвергли бы по
//! формату, но держаться это должно на подписи, а не на везении разбора.
//!
//! Подпись каталога отвечает на вопрос «какой файл качать». Подпись самого
//! пакета проверяет `pkg` при установке: право `devices` без подписи ключом
//! системы он не даёт (Д2). Каталог, подменённый по дороге, не сойдётся с
//! подписью; пакет, подменённый на сервере, не сойдётся с SHA-256 из
//! подписанного каталога, а собранный заново — с подписью пакета.

use crate::from_hex;

/// Приставка, отделяющая подпись каталога от подписи чего угодно другого.
pub const DOMAIN: &[u8] = b"freeos driver catalogue v1\n";

/// Версия формата, которую понимает этот разбор.
pub const FORMAT: u32 = 1;

/// Сколько байт каталога имеет смысл читать.
///
/// Столько же, сколько индекса: запись — около двухсот байт, восемьдесят
/// записей хватит надолго. Предел назван потому, что файл приходит из сети.
pub const LIMIT: usize = crate::index::LIMIT;

/// Имя файла каталога в репозитории.
pub const FILE: &str = "drivers";

/// Имя файла подписи каталога в репозитории.
pub const SIGNATURE_FILE: &str = "drivers.sig";

/// Почему каталог не разобрался или нужной записи в нём нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Первой значащей строкой обязана быть `format=<число>`.
    NoFormat,
    /// Каталог новее, чем эта система.
    Format(u32),
    /// Для этого устройства и этой архитектуры драйвера в каталоге нет.
    NoDriver,
    /// Запись нашлась, но в ней не хватает поля или поле не разбирается.
    Field(&'static str),
}

impl Error {
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::NoFormat => "this is not a driver catalogue (no format= line)",
            Self::Format(_) => "the driver catalogue is in a newer format than this system understands",
            Self::NoDriver => "the driver catalogue has nothing for this device on this architecture",
            Self::Field(name) => name,
        }
    }
}

/// Одна запись каталога: пакет, который обслуживает устройство.
#[derive(Debug, Clone, Copy)]
pub struct Driver<'a> {
    /// Имя пакета — как в его манифесте.
    pub package: &'a str,
    pub version: &'a str,
    pub arch: &'a str,
    /// Имя файла на сервере, рядом с каталогом. Только имя, без пути — по той
    /// же причине, что у индекса (см. [`crate::Image::file`]).
    pub file: &'a str,
    pub size: u64,
    pub sha256: [u8; 32],
    /// Пакеты, без которых этот не ставится (23.12, `requires` манифеста:
    /// прошивки драйвер-хоста), через пробел; их записи — в этом же каталоге.
    pub requires: &'a str,
    /// SHA-256 манифеста пакета (23.12): та же версия, но другое содержимое.
    pub manifest: Option<[u8; 32]>,
}

/// Разобранный каталог: ссылка на текст, записи — срезы поверх него.
#[derive(Debug, Clone, Copy)]
pub struct Catalogue<'a> {
    text: &'a str,
}

impl<'a> Catalogue<'a> {
    /// Проверить заголовок и приготовиться к поиску.
    pub fn parse(text: &'a str) -> Result<Self, Error> {
        match crate::format_of(text) {
            Some(FORMAT) => Ok(Self { text }),
            Some(other) => Err(Error::Format(other)),
            None => Err(Error::NoFormat),
        }
    }

    /// Найти пакет для устройства `vendor:device` и архитектуры.
    ///
    /// Первую подходящую запись: на пару «устройство, архитектура» каталог
    /// обязан предлагать один пакет, и выбор из нескольких означал бы, что
    /// сервер предлагает машине решить, что ей ставить.
    ///
    /// `subsystem` — подсистема карты (23.12): запись `drives` с подсистемой
    /// (`vvvv:dddd/ssss:ssss`) берёт только такую карту; без неё у вызывающего
    /// (`None`) — только записи без подсистемы.
    pub fn find(&self, vendor: u16, device: u16, subsystem: Option<(u16, u16)>, arch: &str) -> Result<Driver<'a>, Error> {
        self.records().find(|partial| partial.serves(vendor, device, subsystem, arch)).ok_or(Error::NoDriver)?.finish()
    }

    /// Пакет по имени (23.12: прошивка, которую требует драйвер; обновление
    /// стоящих пакетов-драйверов).
    pub fn package(&self, name: &str, arch: &str) -> Result<Driver<'a>, Error> {
        self.records()
            .find(|partial| partial.arch == Some(arch) && partial.package == Some(name))
            .ok_or(Error::NoDriver)?
            .finish()
    }

    /// Все годные записи архитектуры (испорченные пропускаются).
    pub fn entries(&self, arch: &'a str) -> impl Iterator<Item = Driver<'a>> + 'a {
        self.records().filter(move |partial| partial.arch == Some(arch)).filter_map(|partial| partial.finish().ok())
    }

    fn records(&self) -> Records<'a> {
        Records { lines: self.text.lines() }
    }
}

struct Records<'a> {
    lines: core::str::Lines<'a>,
}

impl<'a> Iterator for Records<'a> {
    type Item = Partial<'a>;

    fn next(&mut self) -> Option<Partial<'a>> {
        // Поля до первой `[driver]` — заголовок файла (`format=`).
        let mut record: Option<Partial<'a>> = None;
        while let Some(line) = self.lines.clone().next() {
            let line = line.trim();
            if line == RECORD {
                if record.is_some() {
                    return record;
                }
                record = Some(Partial::default());
                self.lines.next();
                continue;
            }
            self.lines.next();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (Some(partial), Some((key, value))) = (record.as_mut(), line.split_once('=')) else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "requires" => partial.requires = value,
                "manifest" => partial.manifest = from_hex::<32>(value),
                "drives" => partial.drives = Some(value),
                "arch" => partial.arch = Some(value),
                "package" => partial.package = Some(value),
                "version" => partial.version = Some(value),
                "file" => partial.file = Some(value),
                "size" => partial.size = value.parse::<u64>().ok(),
                "sha256" => partial.sha256 = from_hex::<32>(value),
                // Неизвестное поле — не ошибка, как и в индексе: каталог пишет
                // более новая сборка, и она вправе сказать больше.
                _ => {}
            }
        }
        record
    }
}

/// Строка, с которой начинается запись.
const RECORD: &str = "[driver]";

#[derive(Default)]
struct Partial<'a> {
    drives: Option<&'a str>,
    arch: Option<&'a str>,
    package: Option<&'a str>,
    version: Option<&'a str>,
    file: Option<&'a str>,
    size: Option<u64>,
    sha256: Option<[u8; 32]>,
    requires: &'a str,
    manifest: Option<[u8; 32]>,
}

impl<'a> Partial<'a> {
    /// Та ли это запись. Разбор `drives` — общий с манифестом пакета
    /// (`fpk::Drive`): разойдись они, каталог называл бы одно, а
    /// установленный пакет — другое.
    fn serves(&self, vendor: u16, device: u16, subsystem: Option<(u16, u16)>, arch: &str) -> bool {
        self.arch == Some(arch)
            && self
                .drives
                .unwrap_or("")
                .split_whitespace()
                .filter_map(fpk::Drive::parse)
                .any(|drive| drive.matches(vendor, device, subsystem))
    }

    fn finish(self) -> Result<Driver<'a>, Error> {
        let package = self.package.ok_or(Error::Field("the catalogue entry has no package"))?;
        let version = self.version.ok_or(Error::Field("the catalogue entry has no version"))?;
        let arch = self.arch.ok_or(Error::Field("the catalogue entry has no arch"))?;
        let file = self.file.ok_or(Error::Field("the catalogue entry has no file name"))?;
        let size = self.size.ok_or(Error::Field("the catalogue entry has no usable size"))?;
        let sha256 = self.sha256.ok_or(Error::Field("the catalogue entry has no usable sha256"))?;
        if file.is_empty() || file.contains('/') || file.contains('\\') || file.starts_with('.') {
            // Имя приходит из сети и становится запросом к серверу; разделитель
            // в нём означал бы, что каталог волен назвать любой файл.
            return Err(Error::Field("the catalogue names a file with a path in it"));
        }
        Ok(Driver { package, version, arch, file, size, sha256, requires: self.requires, manifest: self.manifest })
    }
}

/// Хеш, который подписывается и проверяется.
#[must_use]
pub fn digest(catalogue: &[u8]) -> [u8; 32] {
    let mut hasher = fpk::Hasher::new();
    hasher.update(DOMAIN);
    hasher.update(catalogue);
    hasher.finish()
}

/// Сборка каталога — то, что делает машина, выкладывающая репозиторий.
#[cfg(feature = "build")]
pub mod build {
    use alloc::string::String;

    use crate::to_hex;

    /// Один пакет-драйвер, который надо предложить.
    pub struct Offer<'a> {
        /// Устройства через пробел, `vendor:device` — как поле `drives`
        /// манифеста пакета, из которого запись и составляется.
        pub drives: &'a str,
        pub arch: &'a str,
        pub package: &'a str,
        pub version: &'a str,
        pub file: &'a str,
        pub size: u64,
        pub sha256: [u8; 32],
        /// `requires` манифеста через пробел (23.12); у прошивки, которую
        /// требуют, `drives` пуст.
        pub requires: &'a str,
        /// SHA-256 манифеста пакета.
        pub manifest: Option<[u8; 32]>,
    }

    /// Составить текст каталога. Хозяин формата один — этот крейт.
    #[must_use]
    pub fn render(offers: &[Offer<'_>]) -> String {
        let mut out = String::new();
        out.push_str("# FossAi driver catalogue: which package drives a device the kernel does not know.\n");
        out.push_str("# Signed by drivers.sig; the signature covers this file byte for byte.\n");
        out.push_str("# One [driver] record per package and architecture.\n");
        out.push_str(&alloc::format!("format={}\n", super::FORMAT));
        for offer in offers {
            out.push_str("\n[driver]\n");
            out.push_str(&alloc::format!("drives={}\n", offer.drives));
            out.push_str(&alloc::format!("arch={}\n", offer.arch));
            out.push_str(&alloc::format!("package={}\n", offer.package));
            out.push_str(&alloc::format!("version={}\n", offer.version));
            out.push_str(&alloc::format!("file={}\n", offer.file));
            out.push_str(&alloc::format!("size={}\n", offer.size));
            out.push_str(&alloc::format!("sha256={}\n", to_hex(&offer.sha256)));
            if let Some(manifest) = &offer.manifest {
                out.push_str(&alloc::format!("manifest={}\n", to_hex(manifest)));
            }
            if !offer.requires.is_empty() {
                out.push_str(&alloc::format!("requires={}\n", offer.requires));
            }
        }
        out
    }

    /// Составить текст `drivers.sig`. Формат строки тот же, что у `index.sig`,
    /// и читает его тот же [`crate::index::parse_signature`].
    #[must_use]
    pub fn render_signature(signature: &[u8; 64]) -> String {
        let mut out = String::new();
        out.push_str("# Signature of the driver catalogue next to this file, Ed25519 over SHA-256 of it.\n");
        out.push_str(&alloc::format!("{} {}\n", crate::ALGORITHM, to_hex(signature)));
        out
    }
}
