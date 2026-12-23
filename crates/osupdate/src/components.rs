//! Каталог сетевых компонентов (21.12): тяжёлые необязательные пакеты, которые
//! не едут в ISO, а скачиваются после установки (Proton, Chromium, OBS,
//! VLC; дальше — SDK драйверов).
//!
//! # Что лежит на сервере
//!
//! ```text
//!   components      — текст: какой компонент каким файлом, для какой архитектуры
//!   components.sig  — подпись каталога, одной строкой, как у index.sig
//!   <пакет>-<версия>-<арх>.fzc — сам пакет, сжатый контейнером `fzc`
//!   <пакет>-<версия>-<арх>.fpk — или как есть (маленький пакет)
//! ```
//!
//! Рядом с индексом и каталогом драйверов, в том же каталоге репозитория: у
//! ассетов релиза на GitHub путей нет, только имена.
//!
//! # Почему сжатым контейнером
//!
//! Пакет Proton — 2 001 622 515 байт, почти весь предел ассета GitHub (2 ГиБ),
//! а в контейнере `fzc` (куски по 256 КиБ, deflate) — 581 МиБ. Человеку это
//! втрое меньше качать, а релизу — запас до предела. Разжимает машина сама
//! (`sysupdate components`), куски проверяются crc32 по дороге.
//!
//! # Подпись
//!
//! Подписан весь файл, Ed25519 по SHA-256 с приставкой [`DOMAIN`], ключами
//! из `/os-keys` — как каталог драйверов, но приставка своя: подпись каталога
//! драйверов не годится подписью этого каталога, и наоборот. Подпись каталога
//! говорит, какой файл качать и с каким SHA-256; пакет, подменённый на
//! сервере, с ним не сойдётся.
//!
//! # Запись
//!
//! ```text
//!   [component]
//!   id=proton            имя компонента: его пишут установщик и «Параметры»
//!   arch=x86_64
//!   package=proton       имя пакета в манифесте (`/var/lib/pkg/<имя>.pkg`)
//!   version=11
//!   file=proton-11-x86_64.fzc
//!   size=609...          байт файла на сервере
//!   sha256=...           файла на сервере
//!   unpacked=2001622515  байт пакета после разжатия (только у .fzc)
//!   needs=               другие компоненты, которые ставятся раньше
//!   title=Proton         имя для человека
//!   kind=driver          это драйвер, а не программа (23.12): предлагать его
//!   drives=14e4:4365 ... только на машине с такой картой
//! ```

use crate::from_hex;

/// Приставка, отделяющая подпись этого каталога от подписи всего остального.
pub const DOMAIN: &[u8] = b"freeos component catalogue v1\n";

/// Версия формата, которую понимает этот разбор.
pub const FORMAT: u32 = 1;

/// Сколько байт каталога имеет смысл читать (как у индекса).
pub const LIMIT: usize = crate::index::LIMIT;

/// Имя файла каталога в репозитории.
pub const FILE: &str = "components";

/// Имя файла подписи каталога в репозитории.
pub const SIGNATURE_FILE: &str = "components.sig";

/// Самое длинное имя компонента.
pub const MAX_ID: usize = 32;

/// Компоненты прежних выпусков, которые заменены другими: имя, которое надо
/// качать вместо `id` (сам `id`, если замены нет). 21.12: отдельного Wine
/// больше нет - `want=wine` в `/etc/components.cfg` значит Proton.
#[must_use]
pub fn current_id(id: &str) -> &str {
    match id {
        "wine" => "proton",
        other => other,
    }
}

/// Годится ли строка именем компонента: строчные латинские буквы, цифры и
/// дефис, не длиннее [`MAX_ID`]. Имя попадает в пути (`/var/cache/components`)
/// и в командные строки — ничего другого в нём быть не должно.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID
        && !id.starts_with('-')
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Почему каталог не разобрался или нужной записи в нём нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Первой значащей строкой обязана быть `format=<число>`.
    NoFormat,
    /// Каталог новее, чем эта система.
    Format(u32),
    /// Такого компонента для этой архитектуры в каталоге нет.
    NoComponent,
    /// Запись нашлась, но в ней не хватает поля или поле не разбирается.
    Field(&'static str),
}

impl Error {
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::NoFormat => "this is not a component catalogue (no format= line)",
            Self::Format(_) => "the component catalogue is in a newer format than this system understands",
            Self::NoComponent => "the component catalogue has no such component for this architecture",
            Self::Field(name) => name,
        }
    }
}

/// Одна запись каталога.
#[derive(Debug, Clone, Copy)]
pub struct Component<'a> {
    pub id: &'a str,
    pub arch: &'a str,
    /// Имя пакета — как в его манифесте.
    pub package: &'a str,
    pub version: &'a str,
    /// Имя файла на сервере, без пути.
    pub file: &'a str,
    /// Байт файла на сервере.
    pub size: u64,
    /// SHA-256 файла на сервере.
    pub sha256: [u8; 32],
    /// Байт пакета после разжатия; `0` — файл и есть пакет (`.fpk`).
    pub unpacked: u64,
    /// Компоненты, которые ставятся раньше, через пробел или запятую.
    pub needs: &'a str,
    /// Имя для человека (пусто — `id`).
    pub title: &'a str,
    /// Что это (23.12): `driver` — драйвер, пусто — программа.
    pub kind: &'a str,
    /// Карты драйвера, как `drives` манифеста (`vvvv:dddd[/ssss:ssss]`).
    pub drives: &'a str,
    /// SHA-256 манифеста пакета (23.12): в нём хеши всех файлов, а запись
    /// реестра машины - он же. Та же версия с другим содержимым видна по нему.
    pub manifest: Option<[u8; 32]>,
}

impl Component<'_> {
    /// Драйвер, а не программа (23.12): человеку предлагается только там, где
    /// есть карта из `drives`.
    #[must_use]
    pub fn driver(&self) -> bool {
        self.kind == "driver"
    }

    /// Называет ли запись карту `vendor:device`.
    #[must_use]
    pub fn drives(&self, vendor: u16, device: u16, subsystem: Option<(u16, u16)>) -> bool {
        self.drives.split_whitespace().filter_map(fpk::Drive::parse).any(|drive| drive.matches(vendor, device, subsystem))
    }

    /// Сжат ли файл контейнером `fzc` (его надо разжать в `.fpk`).
    #[must_use]
    pub fn packed(&self) -> bool {
        self.file.ends_with(".fzc")
    }

    /// Имя для человека.
    #[must_use]
    pub fn name(&self) -> &str {
        if self.title.is_empty() { self.id } else { self.title }
    }

    /// Нужные раньше компоненты.
    pub fn needs(&self) -> impl Iterator<Item = &str> {
        self.needs.split([' ', ',']).filter(|id| !id.is_empty())
    }
}

/// Разобранный каталог: ссылка на текст, записи — срезы поверх него.
#[derive(Debug, Clone, Copy)]
pub struct Catalogue<'a> {
    text: &'a str,
}

impl<'a> Catalogue<'a> {
    /// Проверить заголовок.
    pub fn parse(text: &'a str) -> Result<Self, Error> {
        match crate::format_of(text) {
            Some(FORMAT) => Ok(Self { text }),
            Some(other) => Err(Error::Format(other)),
            None => Err(Error::NoFormat),
        }
    }

    /// Компонент `id` для архитектуры `arch` (первая подходящая запись).
    pub fn find(&self, id: &str, arch: &str) -> Result<Component<'a>, Error> {
        for record in self.records() {
            if record.id == Some(id) && record.arch == Some(arch) {
                return record.finish();
            }
        }
        Err(Error::NoComponent)
    }

    /// Все годные записи для архитектуры (испорченные пропускаются).
    pub fn entries(&self, arch: &'a str) -> impl Iterator<Item = Component<'a>> + 'a {
        self.records().filter(move |record| record.arch == Some(arch)).filter_map(|record| record.finish().ok())
    }

    fn records(&self) -> Records<'a> {
        Records { lines: self.text.lines() }
    }
}

/// Строка, с которой начинается запись.
const RECORD: &str = "[component]";

struct Records<'a> {
    lines: core::str::Lines<'a>,
}

impl<'a> Iterator for Records<'a> {
    type Item = Partial<'a>;

    fn next(&mut self) -> Option<Partial<'a>> {
        // До первой `[component]` — заголовок файла.
        let mut record: Option<Partial<'a>> = None;
        loop {
            let Some(line) = self.lines.clone().next() else {
                return record;
            };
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
                "id" => partial.id = Some(value),
                "arch" => partial.arch = Some(value),
                "package" => partial.package = Some(value),
                "version" => partial.version = Some(value),
                "file" => partial.file = Some(value),
                "size" => partial.size = value.parse::<u64>().ok(),
                "sha256" => partial.sha256 = from_hex::<32>(value),
                "unpacked" => partial.unpacked = value.parse::<u64>().ok(),
                "needs" => partial.needs = value,
                "title" => partial.title = value,
                "kind" => partial.kind = value,
                "drives" => partial.drives = value,
                "manifest" => partial.manifest = from_hex::<32>(value),
                // Неизвестное поле — не ошибка: каталог пишет более новая сборка.
                _ => {}
            }
        }
    }
}

#[derive(Default)]
struct Partial<'a> {
    id: Option<&'a str>,
    arch: Option<&'a str>,
    package: Option<&'a str>,
    version: Option<&'a str>,
    file: Option<&'a str>,
    size: Option<u64>,
    sha256: Option<[u8; 32]>,
    unpacked: Option<u64>,
    needs: &'a str,
    title: &'a str,
    kind: &'a str,
    drives: &'a str,
    manifest: Option<[u8; 32]>,
}

impl<'a> Partial<'a> {
    fn finish(self) -> Result<Component<'a>, Error> {
        let id = self.id.ok_or(Error::Field("the catalogue entry has no id"))?;
        if !valid_id(id) {
            return Err(Error::Field("the catalogue entry has an id that is not a-z, 0-9 and -"));
        }
        let arch = self.arch.ok_or(Error::Field("the catalogue entry has no arch"))?;
        let package = self.package.ok_or(Error::Field("the catalogue entry has no package"))?;
        if !valid_id(package) {
            return Err(Error::Field("the catalogue entry names a package that is not a-z, 0-9 and -"));
        }
        let version = self.version.ok_or(Error::Field("the catalogue entry has no version"))?;
        let file = self.file.ok_or(Error::Field("the catalogue entry has no file name"))?;
        let size = self.size.ok_or(Error::Field("the catalogue entry has no usable size"))?;
        let sha256 = self.sha256.ok_or(Error::Field("the catalogue entry has no usable sha256"))?;
        if file.is_empty() || file.contains('/') || file.contains('\\') || file.starts_with('.') {
            // Имя приходит из сети и становится запросом к серверу.
            return Err(Error::Field("the catalogue names a file with a path in it"));
        }
        let unpacked = self.unpacked.unwrap_or(0);
        if file.ends_with(".fzc") && unpacked == 0 {
            return Err(Error::Field("the catalogue entry of a packed file has no unpacked size"));
        }
        if self.needs.split([' ', ',']).any(|need| !need.is_empty() && !valid_id(need)) {
            return Err(Error::Field("the catalogue entry needs a component with a bad name"));
        }
        Ok(Component { id, arch, package, version, file, size, sha256, unpacked, needs: self.needs, title: self.title, kind: self.kind, drives: self.drives, manifest: self.manifest })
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

    /// Один компонент, который надо предложить.
    pub struct Offer<'a> {
        pub id: &'a str,
        pub arch: &'a str,
        pub package: &'a str,
        pub version: &'a str,
        pub file: &'a str,
        pub size: u64,
        pub sha256: [u8; 32],
        /// Байт пакета после разжатия; 0 — файл и есть пакет.
        pub unpacked: u64,
        pub needs: &'a str,
        pub title: &'a str,
        /// Карты драйвера; пусто — это программа (23.12).
        pub drives: &'a str,
        /// SHA-256 манифеста пакета.
        pub manifest: Option<[u8; 32]>,
    }

    /// Составить текст каталога.
    #[must_use]
    pub fn render(offers: &[Offer<'_>]) -> String {
        let mut out = String::new();
        out.push_str("# FossAi component catalogue: optional packages downloaded after the installation.\n");
        out.push_str("# Signed by components.sig; the signature covers this file byte for byte.\n");
        out.push_str("# One [component] record per component and architecture; .fzc files are fzc containers of the package.\n");
        out.push_str(&alloc::format!("format={}\n", super::FORMAT));
        for offer in offers {
            out.push_str("\n[component]\n");
            out.push_str(&alloc::format!("id={}\n", offer.id));
            out.push_str(&alloc::format!("arch={}\n", offer.arch));
            out.push_str(&alloc::format!("package={}\n", offer.package));
            out.push_str(&alloc::format!("version={}\n", offer.version));
            out.push_str(&alloc::format!("file={}\n", offer.file));
            out.push_str(&alloc::format!("size={}\n", offer.size));
            out.push_str(&alloc::format!("sha256={}\n", to_hex(&offer.sha256)));
            if let Some(manifest) = &offer.manifest {
                out.push_str(&alloc::format!("manifest={}\n", to_hex(manifest)));
            }
            if offer.unpacked > 0 {
                out.push_str(&alloc::format!("unpacked={}\n", offer.unpacked));
            }
            if !offer.needs.is_empty() {
                out.push_str(&alloc::format!("needs={}\n", offer.needs));
            }
            if !offer.title.is_empty() {
                out.push_str(&alloc::format!("title={}\n", offer.title));
            }
            if !offer.drives.is_empty() {
                out.push_str(&alloc::format!("kind=driver\ndrives={}\n", offer.drives));
            }
        }
        out
    }

    /// Составить текст `components.sig` (формат строки как у `index.sig`).
    #[must_use]
    pub fn render_signature(signature: &[u8; 64]) -> String {
        let mut out = String::new();
        out.push_str("# Signature of the component catalogue next to this file, Ed25519 over SHA-256 of it.\n");
        out.push_str(&alloc::format!("{} {}\n", crate::ALGORITHM, to_hex(signature)));
        out
    }
}
