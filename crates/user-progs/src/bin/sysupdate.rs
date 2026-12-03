//! `sysupdate` — обновление системы по сети.
//!
//! ```text
//!   sysupdate check [путь]   что предлагает сервер и новее ли оно нашего
//!   sysupdate get   [путь]   скачать и проверить, ничего не устанавливая
//!   sysupdate apply [файл]   поставить скачанное в свободный слот
//!   sysupdate driver vvvv:dddd [путь]
//!                            скачать драйвер устройства из каталога
//!   sysupdate drivers [путь] скачать каталог драйверов, проверить подпись и
//!                            положить в /var/cache/drivers/catalogue (03.12)
//! ```
//!
//! # Драйверы (веха «драйверы по VID:PID», Д4)
//!
//! Рядом с индексом в репозитории лежит каталог драйверов (`drivers` и
//! `drivers.sig`, формат — `osupdate::drivers`). `driver` проверяет его подпись
//! теми же ключами `/os-keys`, находит пакет для устройства и этой архитектуры,
//! качает его в `/var/cache/drivers/driver.fpk` и сверяет размер и SHA-256 с
//! подписанным каталогом. Ставит пакет не эта программа, а `pkg`: подпись
//! самого пакета и право `devices` проверяет установщик (Д2). Зовёт всё это
//! служба `drvd`, когда ни среди установленных пакетов, ни на `/media` драйвера
//! не нашлось.
//!
//! Серверы те же, что для обновлений, из того же `update.cfg`: репозиторий у
//! машины один, и второй список адресов однажды разошёлся бы с первым.
//!
//! # Порядок, в котором машина обновляется
//!
//! ```text
//!   index → подпись индекса → сравнение версий → загрузка в /var/cache/updates
//!         → SHA-256 → apply (подпись контейнера проверяет ядро) → перезагрузка
//!         → три попытки → возврат на прежний слот сам, если не поднялось
//! ```
//!
//! # Почему качает программа, а ставит ядро
//!
//! Потому что это разные права. Скачать файл и положить его на раздел состояния
//! умеет третье кольцо: сокеты и файлы у него есть. А запись в слот идёт **мимо
//! файловой системы** — прямо в сектора неактивного раздела и в FAT-том ESP,
//! который никто не монтировал; отдать это программе значило бы отдать ей
//! блочное устройство. Поэтому последний шаг — системный вызов `SYS_UPDATE`, и
//! подпись контейнера проверяет ядро, а не мы.
//!
//! # Зачем тогда проверять подпись индекса здесь
//!
//! Она отвечает на другой вопрос: стоит ли вообще тащить по сети десятки
//! мегабайт и что именно тащить. Подменённый индекс без проверки означал бы
//! «качайте что попало и сколько попало» — отказ в обслуживании, который ядро
//! поймает только в конце, потратив полчаса и место на разделе. Ключи для этой
//! проверки те же самые, `/os-keys`, и разбор тот же (`osupdate`).
//!
//! # Серверов теперь несколько, и это главное в фазе 39a
//!
//! `update.cfg` содержит столько строк `server=`, сколько нужно; первый не
//! ответил — берём следующий. Второй канал — GitHub Releases, и он **обязан**
//! идти по HTTPS: другого GitHub не отдаёт. Отсюда весь TLS (крейты `tls` и
//! `x509`) и хранилище корней `ca.pem` рядом с этим файлом.
//!
//! Транспорт при этом ничего не решает: доверие как держалось на подписи
//! Ed25519, так и держится. TLS нужен затем, чтобы GitHub вообще ответил, а не
//! затем, чтобы ему поверить.
//!
//! # Откуда берутся настройки
//!
//! Из `update.cfg` и `ca.pem` — сначала `/etc`, потом эталон образа (см.
//! `config_path`). Ровно тот случай, ради которого умолчания и заведены: адреса
//! репозиториев и набор корней приезжают с образом, а машина, которой нужны
//! другие, кладёт свои файлы в `/etc`, и обновление образа их не трогает.

#![no_std]
#![no_main]

use osupdate::drivers::{self, Catalogue};
use osupdate::index::{self, Index};
use osupdate::keys::{self, Trusted};
use user_progs::{
    Args, ERR_UPDATE_REFUSED, FileWriter, Line, SLOT_B, apply_update, close, config_path, error,
    exit, http, open, println, read, time_now, uid,
};

/// Имя файла настроек.
const CONFIG: &str = "update.cfg";

/// Имя файла с доверенными корнями.
const CA: &str = "ca.pem";

/// Куда кладётся скачанное.
///
/// `/var` — раздел состояния: единственное место, куда система вообще пишет.
/// Имя фиксированное, а не из индекса, и это не мелочь: имя из индекса пришло бы
/// из сети, а вслед за ним пришлось бы решать, что делать с накопившимися
/// файлами. Один файл, перезаписываемый каждый раз, не накапливается.
const CACHE_DIR: &str = "/var/cache";
const CACHE_UPDATES: &str = "/var/cache/updates";
const CACHE_FILE: &str = "/var/cache/updates/system.fpk";

/// Куда кладётся скачанный драйвер. Имя фиксированное по той же причине, что у
/// образа: имя из каталога пришло бы из сети.
const CACHE_DRIVERS: &str = "/var/cache/drivers";
const DRIVER_FILE: &str = "/var/cache/drivers/driver.fpk";

/// Куда `drivers` кладёт проверенный каталог драйверов (03.12): по нему служба
/// `drvd` считает «необязательные обновления драйверов».
const CATALOGUE_FILE: &str = "/var/cache/drivers/catalogue";

/// Где лежат доверенные ключи. Тот же файл, что читает ядро.
const KEYS: &str = "/os-keys";

/// Версия, с которой машина работает сейчас.
const OS_RELEASE: &str = "/os-release";

/// Сколько репозиториев помещается в список.
///
/// Четыре при двух используемых (свой сервер и GitHub). Предел существует
/// потому, что список лежит в массиве, а не потому, что больше не бывает.
const MAX_SERVERS: usize = 4;

/// Для какой архитектуры собрана эта программа.
///
/// Строка та же, что пишет в манифест и в индекс `xtask` (`Arch::name`), и та
/// же, с которой сверяется ядро при `apply`. Разъехавшись, они дали бы «в
/// индексе нет ничего для этой машины» на репозитории, где всё есть.
#[cfg(target_arch = "x86_64")]
const ARCH: &str = "x86_64";
#[cfg(target_arch = "aarch64")]
const ARCH: &str = "aarch64";

/// Рабочий буфер: сюда читается тело ответа.
///
/// Статик, а не массив на стеке: стека у программы 64 КиБ, и восьмикилобайтный
/// буфер в кадре — это восьмая его часть на всю глубину вызовов, включая
/// проверку подписи, которая и так близко ко дну (фаза 38, дефект 4).
static mut SCRATCH: [u8; 8 * 1024] = [0; 8 * 1024];

/// Буфер под байты **с провода**.
///
/// Отдельный от `SCRATCH` потому, что при HTTPS их два разных потока: в этом
/// лежит зашифрованное, только что прочитанное из сокета, в том —
/// расшифрованное. При обычном HTTP он не используется вовсе.
static mut WIRE: [u8; 4 * 1024] = [0; 4 * 1024];

/// Буфер записи скачиваемого файла (фаза 65f): на диск уходят куски по
/// 64 КиБ — шестнадцать целых блоков ext2, — а не по сегменту сети.
static mut OUTPUT: [u8; 64 * 1024] = [0; 64 * 1024];

/// Буфер под индекс и его подпись.
static mut TEXT: [u8; index::LIMIT] = [0; index::LIMIT];

/// Буфер под файл ключей.
static mut KEYFILE: [u8; keys::LIMIT] = [0; keys::LIMIT];

/// Буферы соединения TLS — почти шестьдесят килобайт.
///
/// В статике, а не на стеке, по той же причине, что и всё остальное здесь: стек
/// программы — 64 КиБ, и одно рукопожатие целиком его бы и заняло.
static mut TLS_IO: tls::Buffers = tls::Buffers::new();

/// Текст `ca.pem`, как он прочитан с диска.
static mut CA_TEXT: [u8; 16 * 1024] = [0; 16 * 1024];

/// Он же, разобранный в DER: сюда указывают корни хранилища.
static mut CA_DER: [u8; 12 * 1024] = [0; 12 * 1024];

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: пара (argc, argv) приходит от ядра, которое собрало её из
    // командной строки и держит живой всё время работы программы.
    let args = unsafe { Args::new(argc, argv) };
    let Some(command) = args.get(1) else {
        usage();
        exit(2);
    };
    let argument = args.get(2);

    match command {
        "check" => exit(check(argument)),
        "get" => exit(get(argument)),
        "apply" => exit(apply(argument.unwrap_or(CACHE_FILE))),
        "driver" => exit(driver(argument, args.get(3))),
        "drivers" => exit(keep_catalogue(argument)),
        _ => {
            usage();
            exit(2);
        }
    }
}

fn usage() {
    println("usage: sysupdate check|get [repository path]");
    println("       sysupdate apply [file]");
    println("       sysupdate driver vvvv:dddd [repository path]");
    println("       sysupdate drivers [repository path]");
    println("  the servers are named in /etc/update.cfg, or in the image defaults");
}

/// Строка адреса, собираемая по кусочкам.
///
/// Своя, а не [`user_progs::Path`]: тот собирается под предел путей файловой
/// системы, а здесь предел другой и другой смысл — это адрес целиком, и у
/// GitHub он с подписью в тысячу знаков.
struct Text {
    buffer: [u8; http::MAX_URL],
    len: usize,
}

impl Text {
    const fn new() -> Self {
        Self { buffer: [0; http::MAX_URL], len: 0 }
    }

    fn push(&mut self, text: &str) -> bool {
        if self.len + text.len() > self.buffer.len() {
            return false;
        }
        self.buffer[self.len..self.len + text.len()].copy_from_slice(text.as_bytes());
        self.len += text.len();
        true
    }

    fn push_u16(&mut self, mut value: u16) -> bool {
        let mut digits = [0u8; 5];
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        // SAFETY: в `digits` записаны только цифры ASCII.
        self.push(unsafe { core::str::from_utf8_unchecked(&digits[at..]) })
    }

    fn as_str(&self) -> &str {
        // SAFETY: в буфер попадают только байты из `&str`, то есть UTF-8.
        unsafe { core::str::from_utf8_unchecked(&self.buffer[..self.len]) }
    }
}

/// Один репозиторий: адрес, оканчивающийся косой чертой.
struct Server {
    base: Text,
}

impl Server {
    /// Собрать полный адрес файла в этом репозитории.
    fn url(&self, name: &str, out: &mut Text) -> bool {
        out.len = 0;
        out.push(self.base.as_str()) && out.push(name)
    }
}

/// Список репозиториев в том порядке, в котором их пробовать.
struct Servers {
    list: [Server; MAX_SERVERS],
    len: usize,
}

/// Прочитать настройки и собрать список репозиториев.
///
/// `override_path` — второй аргумент командной строки. Он **не** заменяет
/// сервер, только путь на нём: адрес репозитория — это решение о машине, и
/// принимать его из строки, набранной в чужой оболочке, не стоит. Применяется он
/// только к записям, заданным старым способом (`server=` без схемы): у записи,
/// заданной полным адресом, путь — часть адреса.
fn servers(override_path: Option<&str>) -> Option<Servers> {
    let Some(path) = config_path(CONFIG) else {
        Line::to_log()
            .str("sysupdate: no ")
            .str(CONFIG)
            .str(" in /etc nor in the image defaults")
            .end();
        return None;
    };
    let fd = open(path.as_str());
    if fd < 0 {
        Line::to_log()
            .str("sysupdate: cannot read ")
            .str(path.as_str())
            .end();
        return None;
    }
    // SAFETY: статик читается и разбирается только здесь, и только этой задачей:
    // программа однопоточная, а до второй копии себя ей не дотянуться.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(SCRATCH) };
    let got = read(fd, buffer);
    close(fd);
    if got <= 0 {
        error("sysupdate: the configuration file is empty\n");
        return None;
    }
    let Ok(text) = core::str::from_utf8(&buffer[..got as usize]) else {
        error("sysupdate: the configuration file is not text\n");
        return None;
    };

    let mut out = Servers {
        list: [const { Server { base: Text::new() } }; MAX_SERVERS],
        len: 0,
    };
    // Старая запись — три строки: `server=` с именем, `port=` и `path=`. Она
    // осталась рабочей намеренно: этот файл лежит на разделе состояния у каждой
    // уже установленной машины, и обновление до него не дотягивается. Ломать
    // его — значит выключить обновления ровно тем, кто уже обновлялся.
    let mut host: Option<&str> = None;
    let mut port = 80u16;
    let mut repo: Option<&str> = None;

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "server" => {
                if value.starts_with("http://") || value.starts_with("https://") {
                    // Полный адрес — сам себе репозиторий.
                    if out.len == MAX_SERVERS {
                        error("sysupdate: more server= lines than this system will hold\n");
                        continue;
                    }
                    let entry = &mut out.list[out.len];
                    entry.base.len = 0;
                    if !entry.base.push(value) {
                        error("sysupdate: that repository address is too long\n");
                        continue;
                    }
                    if !value.ends_with('/') && !entry.base.push("/") {
                        continue;
                    }
                    out.len += 1;
                } else {
                    // Старая запись: собирается после того, как прочитаны все
                    // строки, — `port=` и `path=` вправе стоять после неё.
                    host = Some(value);
                }
            }
            "port" => port = value.parse::<u16>().unwrap_or(80),
            "path" => repo = Some(value),
            _ => {}
        }
    }

    if let Some(host) = host {
        // Старая запись становится **первой** в списке: до фазы 39a она была
        // единственной, и машина, у которой в `/etc` лежит своя, обязана
        // по-прежнему ходить туда в первую очередь.
        let mut entry = Server { base: Text::new() };
        let mut ok = entry.base.push("http://") && entry.base.push(host);
        if port != 80 {
            ok = ok && entry.base.push(":") && entry.base.push_u16(port);
        }
        let wanted = override_path.or(repo).unwrap_or("/");
        if !wanted.starts_with('/') {
            ok = ok && entry.base.push("/");
        }
        ok = ok && entry.base.push(wanted);
        if !wanted.ends_with('/') {
            ok = ok && entry.base.push("/");
        }
        if !ok {
            error("sysupdate: that repository path is too long\n");
            return None;
        }
        if out.len == MAX_SERVERS {
            out.len -= 1;
        }
        out.list[..out.len + 1].rotate_right(1);
        out.list[0] = entry;
        out.len += 1;
    }

    if out.len == 0 {
        error("sysupdate: no server= line in the configuration\n");
        return None;
    }
    for index in 0..out.len {
        Line::new()
            .str("sysupdate: repository ")
            .str(out.list[index].base.as_str())
            .end();
    }
    Some(out)
}

/// Прочитать `ca.pem` и построить хранилище корней.
///
/// Отсутствие файла — не ошибка: репозиторий по обычному HTTP работает и без
/// него. Ошибка — молчание об этом, поэтому здесь строка в журнал.
fn trusted_roots() -> Option<x509::Store<'static>> {
    let path = config_path(CA)?;
    let fd = open(path.as_str());
    if fd < 0 {
        return None;
    }
    // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
    let text_buffer = unsafe { &mut *core::ptr::addr_of_mut!(CA_TEXT) };
    let got = read(fd, text_buffer);
    close(fd);
    let Ok(text) = core::str::from_utf8(&text_buffer[..got.max(0) as usize]) else {
        error("sysupdate: ca.pem is not text\n");
        return None;
    };
    // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
    let der = unsafe { &mut *core::ptr::addr_of_mut!(CA_DER) };
    match x509::Store::parse_pem(text, der) {
        Ok(store) if store.is_empty() => {
            error("sysupdate: ca.pem holds no certificate\n");
            None
        }
        Ok(store) => Some(store),
        Err(err) => {
            Line::to_log()
                .str("sysupdate: ca.pem: ")
                .str(err.text())
                .end();
            None
        }
    }
}

/// Что предлагает сервер.
struct Offer {
    version: [u8; 32],
    version_len: usize,
    file: [u8; 64],
    file_len: usize,
    size: u64,
    sha256: [u8; 32],
    /// Который из репозиториев ответил.
    server: usize,
}

impl Offer {
    fn version(&self) -> &str {
        // SAFETY: копировалось из `&str`.
        unsafe { core::str::from_utf8_unchecked(&self.version[..self.version_len]) }
    }

    fn file(&self) -> &str {
        // SAFETY: копировалось из `&str`.
        unsafe { core::str::from_utf8_unchecked(&self.file[..self.file_len]) }
    }
}

/// Обойти репозитории по очереди и взять предложение у первого, кто ответил.
///
/// Порядок обязателен: **сначала подпись, потом содержимое**. Разобрать сначала,
/// а проверить потом — значит принять решение по неподписанным данным и
/// объяснять потом, почему машина полезла качать файл, которого никто не
/// подписывал.
fn offer(servers: &Servers, trust: &mut Option<http::Trust<'static>>) -> Option<Offer> {
    let trusted = trusted_keys()?;

    for index in 0..servers.len {
        let server = &servers.list[index];
        let Some(index_text) = signed_text(server, &INDEX_FILES, &trusted, trust) else {
            continue;
        };

        let parsed = match Index::parse(index_text) {
            Ok(parsed) => parsed,
            Err(err) => {
                Line::to_log().str("sysupdate: ").str(err.text()).end();
                continue;
            }
        };
        let image = match parsed.image(ARCH) {
            Ok(image) => image,
            Err(err) => {
                Line::to_log().str("sysupdate: ").str(err.text()).end();
                continue;
            }
        };

        let mut offer = Offer {
            version: [0; 32],
            version_len: 0,
            file: [0; 64],
            file_len: 0,
            size: image.size,
            sha256: image.sha256,
            server: index,
        };
        if image.version.len() > offer.version.len() || image.file.len() > offer.file.len() {
            error("sysupdate: the index entry names things too long to be real\n");
            continue;
        }
        offer.version_len = image.version.len();
        offer.version[..offer.version_len].copy_from_slice(image.version.as_bytes());
        offer.file_len = image.file.len();
        offer.file[..offer.file_len].copy_from_slice(image.file.as_bytes());
        return Some(offer);
    }

    println("sysupdate: no repository in the configuration offered an update");
    None
}

/// Подписанный файл репозитория: имена двух файлов и как считать хеш.
struct SignedFiles {
    /// Как файл называется в строках журнала: «index», «driver catalogue».
    what: &'static str,
    file: &'static str,
    signature: &'static str,
    digest: fn(&[u8]) -> [u8; 32],
}

const INDEX_FILES: SignedFiles = SignedFiles {
    what: "index",
    file: "index",
    signature: "index.sig",
    digest: index::digest,
};

const CATALOGUE_FILES: SignedFiles = SignedFiles {
    what: "driver catalogue",
    file: drivers::FILE,
    signature: drivers::SIGNATURE_FILE,
    digest: drivers::digest,
};

/// Скачать текстовый файл репозитория и его подпись и проверить её.
///
/// Возвращает текст, только если подпись сошлась: **сначала подпись, потом
/// содержимое** (см. [`offer`]). Одна функция на индекс и на каталог драйверов,
/// чтобы порядок проверок у них не разошёлся.
fn signed_text(
    server: &Server,
    files: &SignedFiles,
    trusted: &Trusted,
    trust: &mut Option<http::Trust<'static>>,
) -> Option<&'static str> {
    let text = fetch_text(server, files.file, trust)?;
    // Подпись читается **после** файла и в тот же буфер нельзя: файл нужен
    // целиком, чтобы посчитать по нему хеш. Поэтому под подпись — стек: она
    // короткая, строка на 140 знаков.
    let mut signature_text = [0u8; 256];
    let signature_len = fetch_into(server, files.signature, &mut signature_text, trust)?;
    let Ok(signature_text) = core::str::from_utf8(&signature_text[..signature_len]) else {
        Line::to_log().str("sysupdate: ").str(files.signature).str(" is not text").end();
        return None;
    };
    let Some(signature) = index::parse_signature(signature_text) else {
        Line::to_log()
            .str("sysupdate: ")
            .str(files.signature)
            .str(" does not hold an ed25519 signature")
            .end();
        return None;
    };

    // Строки отказа и согласия — одной записью: стенд ищет их целиком, а
    // вывод служб и оболочки идёт в ту же линию вперемежку.
    let digest = (files.digest)(text.as_bytes());
    if !trusted.verifies(&digest, &signature) {
        Line::to_log()
            .str("sysupdate: the ")
            .str(files.what)
            .str(" signature does not match any key this system trusts")
            .end();
        return None;
    }
    Line::new().str("sysupdate: the ").str(files.what).str(" is signed by a key this system trusts").end();
    Some(text)
}

/// Прочитать `/os-keys` — те же ключи, которыми ядро проверяет контейнер.
fn trusted_keys() -> Option<Trusted> {
    let fd = open(KEYS);
    if fd < 0 {
        Line::to_log()
            .str("sysupdate: this system trusts no update keys (no ")
            .str(KEYS)
            .str("); refusing")
            .end();
        return None;
    }
    // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(KEYFILE) };
    let got = read(fd, buffer);
    close(fd);
    let text = match core::str::from_utf8(&buffer[..got.max(0) as usize]) {
        Ok(text) => text,
        Err(_) => {
            error("sysupdate: /os-keys is not text\n");
            return None;
        }
    };
    let trusted = Trusted::parse(text);
    if trusted.is_empty() {
        error("sysupdate: /os-keys lists no usable key; refusing\n");
        return None;
    }
    Some(trusted)
}

/// Скачать небольшой текстовый файл в общий буфер и вернуть его как строку.
fn fetch_text(
    server: &Server,
    name: &str,
    trust: &mut Option<http::Trust<'static>>,
) -> Option<&'static str> {
    // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(TEXT) };
    let len = fetch_into(server, name, buffer, trust)?;
    match core::str::from_utf8(&buffer[..len]) {
        Ok(text) => Some(text),
        Err(_) => {
            error("sysupdate: the index is not text\n");
            None
        }
    }
}

/// Скачать небольшой файл в буфер вызывающего. Возвращает длину.
fn fetch_into(
    server: &Server,
    name: &str,
    out: &mut [u8],
    trust: &mut Option<http::Trust<'static>>,
) -> Option<usize> {
    let mut url = Text::new();
    if !server.url(name, &mut url) {
        error("sysupdate: that path is too long\n");
        return None;
    }
    let mut filled = 0usize;
    let mut overflow = false;
    let result = with_buffers(|io| {
        http::get(url.as_str(), trust.as_mut(), io, &mut |chunk: &[u8]| {
            if filled + chunk.len() > out.len() {
                overflow = true;
                return false;
            }
            out[filled..filled + chunk.len()].copy_from_slice(chunk);
            filled += chunk.len();
            true
        })
    });
    match result {
        Ok(_) => Some(filled),
        Err(err) => {
            if overflow {
                Line::to_log()
                    .str("sysupdate: ")
                    .str(name)
                    .str(" is larger than this system will read")
                    .end();
            } else {
                complain(name, err);
            }
            None
        }
    }
}

/// Одолжить оба рабочих буфера тому, кто качает.
///
/// Замыканием, а не двумя ссылками наружу: статики берутся в одном месте, и
/// одно место проще проверить глазами, чем шесть.
fn with_buffers<T>(body: impl FnOnce(&mut http::Buffers<'_>) -> T) -> T {
    // SAFETY: статики принадлежат этой задаче, см. пояснение в `servers`.
    let wire = unsafe { &mut *core::ptr::addr_of_mut!(WIRE) };
    // SAFETY: то же самое.
    let scratch = unsafe { &mut *core::ptr::addr_of_mut!(SCRATCH) };
    let mut io = http::Buffers { wire, body: scratch };
    body(&mut io)
}

/// Сказать про отказ HTTP вслух и с числом там, где число есть.
fn complain(name: &str, err: http::Error) {
    let mut line = Line::to_log();
    line.str("sysupdate: ").str(name).str(": ").str(err.text());
    if let http::Error::Status(code) = err {
        line.str(" (").signed(i64::from(code)).str(")");
    }
    if let http::Error::Short { got, want } = err {
        line.str(" (")
            .signed(got as i64)
            .str(" of ")
            .signed(want as i64)
            .str(" bytes)");
    }
    line.end();
}

/// Собрать всё, что нужно для похода в сеть: список серверов и доверие.
fn prepare(path: Option<&str>) -> Option<(Servers, Option<http::Trust<'static>>)> {
    let servers = servers(path)?;
    let roots = trusted_roots();
    let trust = roots.map(|roots| {
        println("sysupdate: https is available; the roots come from ca.pem");
        // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
        let buffers = unsafe { &mut *core::ptr::addr_of_mut!(TLS_IO) };
        // Часы нужны, чтобы проверять сроки действия сертификатов. Ноль
        // означает «часы неизвестны», и тогда сроки не проверяются — сказать об
        // этом надо вслух, а не молча пропустить проверку.
        let now = time_now() as i64;
        if now == 0 {
            println("sysupdate: this system does not know the date; certificate dates unchecked");
        }
        http::Trust { buffers, roots, now }
    });
    if trust.is_none() {
        println("sysupdate: no ca.pem, so https repositories will be skipped");
    }
    Some((servers, trust))
}

/// `check`: что предлагает сервер и новее ли оно нашего.
fn check(path: Option<&str>) -> i64 {
    let Some((servers, mut trust)) = prepare(path) else { return 1 };
    let Some(offer) = offer(&servers, &mut trust) else { return 1 };

    Line::new()
        .str("sysupdate: the server offers FossAi ")
        .str(offer.version())
        .str(" for ")
        .str(ARCH)
        .str(", ")
        .num(offer.size / (1024 * 1024))
        .str(" MiB")
        .end();

    match installed_version() {
        Some(installed) => {
            let have = installed.as_str();
            Line::new()
                .str("sysupdate: this system runs ")
                .str(have)
                .end();
            if osupdate::newer(offer.version(), have) {
                println("sysupdate: that is newer; run 'sysupdate get' to download it");
                0
            } else {
                // Не ошибка: «новее ничего нет» — это нормальный, самый частый
                // ответ. Код возврата всё-таки отличается от нуля, потому что
                // спрашивать об этом будет не только человек.
                println("sysupdate: nothing newer is offered");
                3
            }
        }
        None => {
            // Версии своей системы не знаем — значит сравнивать не с чем.
            // Ставить в таком состоянии нельзя: запрет отката держится именно на
            // этом сравнении, и «версия неизвестна, ставим что дают» открыло бы
            // ровно ту дверь, которую он закрывает.
            println("sysupdate: this system does not say which version it is; refusing");
            1
        }
    }
}

/// `get`: скачать и проверить, ничего не устанавливая.
fn get(path: Option<&str>) -> i64 {
    if uid() != 0 {
        println("sysupdate: only root downloads updates");
        return 1;
    }
    let Some((servers, mut trust)) = prepare(path) else { return 1 };
    let Some(offer) = offer(&servers, &mut trust) else { return 1 };

    match installed_version() {
        Some(installed) if !osupdate::newer(offer.version(), installed.as_str()) => {
            Line::new()
                .str("sysupdate: the server offers ")
                .str(offer.version())
                .str(" and this system runs ")
                .str(installed.as_str())
                .end();
            println("sysupdate: nothing to do");
            return 3;
        }
        Some(_) => {}
        None => {
            println("sysupdate: this system does not say which version it is; refusing");
            return 1;
        }
    }

    // Каталог заводится молча: он мог остаться от прошлого раза, и это не
    // ошибка. Отсутствие каталога — тоже: раздел состояния мог быть создан
    // установщиком без него.
    let _ = user_progs::mkdir(CACHE_DIR, 0o755);
    let _ = user_progs::mkdir(CACHE_UPDATES, 0o755);

    // Образ берётся у **того же** репозитория, который отдал подписанный индекс:
    // взять индекс у одного, а файл у другого значило бы проверять хеш не того,
    // что качали.
    let server = &servers.list[offer.server];
    if !download(server, offer.file(), offer.size, &offer.sha256, CACHE_FILE, &mut trust) {
        return 1;
    }

    Line::new()
        .str("sysupdate: downloaded and verified ")
        .str(offer.version())
        .str(" into ")
        .str(CACHE_FILE)
        .end();
    println("sysupdate: run 'sysupdate apply' to put it into the free slot");
    0
}

/// Скачать файл репозитория в `target` и сверить с подписанной записью.
///
/// Размер и SHA-256 — из подписанного индекса или каталога. Не сошлось или
/// оборвалось — файл убирается и возвращается `false`: оставленный, он
/// выглядел бы как готовая загрузка.
fn download(
    server: &Server,
    file: &str,
    size: u64,
    sha256: &[u8; 32],
    target: &str,
    trust: &mut Option<http::Trust<'static>>,
) -> bool {
    let fd = create_truncated(target);
    if fd < 0 {
        Line::to_log()
            .str("sysupdate: cannot write ")
            .str(target)
            .end();
        return false;
    }

    let mut url = Text::new();
    if !server.url(file, &mut url) {
        error("sysupdate: that path is too long\n");
        close(fd);
        return false;
    }

    Line::new()
        .str("sysupdate: downloading ")
        .str(file)
        .str(" (")
        .num(size)
        .str(" bytes)")
        .end();

    let mut hasher = fpk::Hasher::new();
    let mut written = 0u64;
    let mut failed = false;
    // Отчёт о ходе — каждые четыре мегабайта. Молчащая на десять минут
    // программа неотличима от повисшей, а мерить надо тем, что видно снаружи:
    // строкой в журнале.
    let mut reported = 0u64;
    // SAFETY: статик принадлежит этой задаче: программа однопоточная, и буфер
    // нужен только на время этой загрузки.
    let mut output = FileWriter::new(fd, unsafe { &mut *core::ptr::addr_of_mut!(OUTPUT) });
    let mut result = with_buffers(|io| {
        http::get(url.as_str(), trust.as_mut(), io, &mut |chunk: &[u8]| {
            // Хеш считается **по дороге**, а не по записанному файлу: второй
            // проход означал бы прочитать двадцать пять мегабайт ещё раз — и
            // проверить не то, что приехало, а то, что прочиталось со своего же
            // диска.
            hasher.update(chunk);
            if !output.push(chunk) {
                failed = true;
                return false;
            }
            written += chunk.len() as u64;
            if written - reported >= 4 * 1024 * 1024 {
                reported = written;
                Line::new()
                    .str("sysupdate: ")
                    .num(written / (1024 * 1024))
                    .str(" of ")
                    .num(size / (1024 * 1024))
                    .str(" MiB")
                    .end();
            }
            true
        })
    });
    // Хвост из буфера — до закрытия: недописанный, он выглядел бы как
    // обрыв загрузки, а размер сошёлся бы.
    if result.is_ok() && !output.flush() {
        failed = true;
        result = Err(http::Error::SinkFailed);
    }
    close(fd);

    if let Err(err) = result {
        if failed {
            println("sysupdate: writing to /var failed; is there room left?");
        } else {
            complain(file, err);
        }
        // Недокачанный файл убирается: оставленный, он выглядит как готовое
        // обновление, и следующий `apply` наткнётся на него, а не на отказ.
        let _ = user_progs::remove(target);
        return false;
    }

    if written != size {
        Line::new()
            .str("sysupdate: got ")
            .num(written)
            .str(" bytes and the index promised ")
            .num(size)
            .end();
        let _ = user_progs::remove(target);
        return false;
    }
    if hasher.finish() != *sha256 {
        // Подпись контейнера проверит ядро (или `pkg` у драйвера), но сказать
        // об этом надо здесь и сейчас: хеш из **подписанного** индекса не
        // сошёлся, значит по дороге приехало не то, что выложили.
        println("sysupdate: the download does not match the sha256 in the signed index");
        let _ = user_progs::remove(target);
        return false;
    }
    true
}

/// `driver`: скачать драйвер устройства из каталога драйверов (Д4).
///
/// Код возврата: 0 — скачан и сверен, 3 — ни один репозиторий драйвера не
/// предложил (обычный ответ, как «новее ничего нет» у `check`), 1 — отказ.
fn driver(id: Option<&str>, path: Option<&str>) -> i64 {
    if uid() != 0 {
        println("sysupdate: only root downloads drivers");
        return 1;
    }
    let Some(id) = id else {
        usage();
        return 2;
    };
    let Some((vendor, device)) = fpk::parse_drive(id) else {
        Line::new().str("sysupdate: '").str(id).str("' is not vendor:device").end();
        return 2;
    };
    let Some((servers, mut trust)) = prepare(path) else { return 1 };
    let Some(trusted) = trusted_keys() else { return 1 };

    for index in 0..servers.len {
        let server = &servers.list[index];
        let Some(text) = signed_text(server, &CATALOGUE_FILES, &trusted, &mut trust) else {
            continue;
        };
        let found = match Catalogue::parse(text).and_then(|catalogue| catalogue.find(vendor, device, ARCH)) {
            Ok(found) => found,
            Err(err) => {
                Line::new().str("sysupdate: ").str(err.text()).end();
                continue;
            }
        };
        Line::new()
            .str("sysupdate: the catalogue offers ")
            .str(found.package)
            .str(" ")
            .str(found.version)
            .str(" for ")
            .str(id)
            .end();

        let _ = user_progs::mkdir(CACHE_DIR, 0o755);
        let _ = user_progs::mkdir(CACHE_DRIVERS, 0o755);
        // Пакет — у того же репозитория, что отдал подписанный каталог.
        if !download(server, found.file, found.size, &found.sha256, DRIVER_FILE, &mut trust) {
            continue;
        }
        Line::new()
            .str("sysupdate: downloaded and verified ")
            .str(found.package)
            .str(" ")
            .str(found.version)
            .str(" into ")
            .str(DRIVER_FILE)
            .end();
        return 0;
    }

    Line::new().str("sysupdate: no repository offered a driver for ").str(id).end();
    3
}

/// `drivers`: скачать каталог драйверов, проверить подпись и положить на диск
/// (03.12).
///
/// Зачем на диск: служба `drvd` раз в сутки сверяет с ним устройства машины и
/// показывает «Параметрам» и диспетчеру устройств, для чего в каталоге есть
/// драйвер или версия новее поставленной. Лежит он только проверенным — тем же
/// путём, что у `driver`: сначала подпись, потом разбор. Ставить по нему всё
/// равно будет `driver`, который спросит сеть и проверит подпись заново.
///
/// Код возврата: 0 — положен, 1 — ни один репозиторий не отдал годного.
fn keep_catalogue(path: Option<&str>) -> i64 {
    if uid() != 0 {
        println("sysupdate: only root keeps the driver catalogue");
        return 1;
    }
    let Some((servers, mut trust)) = prepare(path) else { return 1 };
    let Some(trusted) = trusted_keys() else { return 1 };

    for index in 0..servers.len {
        let server = &servers.list[index];
        let Some(text) = signed_text(server, &CATALOGUE_FILES, &trusted, &mut trust) else {
            continue;
        };
        if let Err(err) = Catalogue::parse(text) {
            Line::new().str("sysupdate: ").str(err.text()).end();
            continue;
        }
        let records = text.lines().filter(|line| line.trim().strip_prefix("arch=") == Some(ARCH)).count();
        let _ = user_progs::mkdir(CACHE_DIR, 0o755);
        let _ = user_progs::mkdir(CACHE_DRIVERS, 0o755);
        let fd = create_truncated(CATALOGUE_FILE);
        let bytes = text.as_bytes();
        let mut done = 0usize;
        while fd >= 0 && done < bytes.len() {
            let wrote = user_progs::write(fd, &bytes[done..]);
            if wrote <= 0 {
                break;
            }
            done += wrote as usize;
        }
        if fd >= 0 {
            close(fd);
        }
        if done != bytes.len() {
            let _ = user_progs::remove(CATALOGUE_FILE);
            Line::to_log().str("sysupdate: cannot write ").str(CATALOGUE_FILE).end();
            return 1;
        }
        Line::new()
            .str("sysupdate: the driver catalogue lists ")
            .num(records as u64)
            .str(" driver(s) for ")
            .str(ARCH)
            .str("; kept in ")
            .str(CATALOGUE_FILE)
            .end();
        return 0;
    }

    println("sysupdate: no repository offered a driver catalogue");
    1
}

/// `apply`: отдать файл ядру.
fn apply(path: &str) -> i64 {
    Line::new().str("sysupdate: applying ").str(path).end();
    println("sysupdate: this takes a while; the machine stays usable meanwhile");
    let result = apply_update(path);
    match result {
        slot if slot >= 0 => {
            Line::new()
                .str("sysupdate: slot ")
                .str(if slot == SLOT_B { "B" } else { "A" })
                .str(" is active from the next boot")
                .end();
            println("sysupdate: reboot to use it; the previous slot returns by itself if it fails");
            0
        }
        ERR_UPDATE_REFUSED => {
            // Причина уже напечатана ядром — оно единственное её знает целиком.
            println("sysupdate: the system refused this update; the reason is in the log above");
            1
        }
        code => {
            Line::to_log()
                .str("sysupdate: apply failed with code ")
                .signed(code)
                .end();
            1
        }
    }
}

/// Версия установленной системы — из `/os-release` её образа.
struct Version {
    buffer: [u8; 32],
    len: usize,
}

impl Version {
    fn as_str(&self) -> &str {
        // SAFETY: копировалось из `&str`.
        unsafe { core::str::from_utf8_unchecked(&self.buffer[..self.len]) }
    }
}

fn installed_version() -> Option<Version> {
    let fd = open(OS_RELEASE);
    if fd < 0 {
        return None;
    }
    let mut buffer = [0u8; 512];
    let got = read(fd, &mut buffer);
    close(fd);
    let text = core::str::from_utf8(&buffer[..got.max(0) as usize]).ok()?;
    for line in text.lines() {
        let Some(value) = line.trim().strip_prefix("version=") else {
            continue;
        };
        let value = value.trim();
        let mut version = Version { buffer: [0; 32], len: value.len().min(32) };
        version.buffer[..version.len].copy_from_slice(&value.as_bytes()[..version.len]);
        return Some(version);
    }
    None
}

/// Создать файл заново, даже если он уже есть.
///
/// Не `create`: тот отказывается на занятом имени намеренно (см. договор
/// `SYS_CREATE`), а здесь занятое имя — обычное дело: там лежит прошлая
/// загрузка, и она нам не нужна.
fn create_truncated(path: &str) -> i64 {
    user_progs::open_write(path, true, true)
}
