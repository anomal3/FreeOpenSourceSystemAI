//! `sysupdate` — обновление системы по сети.
//!
//! ```text
//!   sysupdate check [путь]   что предлагает сервер и новее ли оно нашего
//!   sysupdate get   [путь]   скачать и проверить, ничего не устанавливая
//!   sysupdate apply [файл]   поставить скачанное в свободный слот
//!   sysupdate install [путь] check + get + apply одной командой — то, что
//!                            делает «Скачать и установить» в «Параметрах»
//!   sysupdate driver vvvv:dddd [путь]
//!                            скачать драйвер устройства из каталога
//!   sysupdate drivers [путь] скачать каталог драйверов, проверить подпись и
//!                            положить в /var/cache/drivers/catalogue (03.12)
//!   sysupdate file <файл.fpk> обновление без сети (14.12): файл с флешки
//!                            проверяется, копируется в /var/cache/updates и
//!                            ставится при перезагрузке, как скачанный
//! ```
//!
//! # GitHub основным, докачка, обновление из файла (14.12)
//!
//! Роман: «качает freeos-0.9.1251-x86_64.fpk (231 МБ) со своего сервера и
//! встаёт на 10–22 % — "сервер замолчал", каждый повтор с нуля». Теперь:
//!
//! * **Все** репозитории из `update.cfg` спрашиваются о подписанном индексе;
//!   берётся самая новая версия, при равных — первый по списку (GitHub в
//!   эталоне первым). Старая копия умолчаний в `/etc` уступает эталону
//!   (`osupdate::servers::is_stock`).
//! * Файл качается со **всех** репозиториев, предлагающих тот же файл (имя,
//!   размер и SHA-256 из подписанного индекса — доверие на нём, а не на
//!   зеркале). Оборвалось или замолчало — недокачанное остаётся
//!   (`system.fpk.part` и записка `system.fpk.want`: какой файл качается), и
//!   загрузка продолжается запросом `Range` с того же места, с паузой и, если
//!   зеркало не двигается, с другого зеркала. Каждый обрыв — строкой в
//!   журнале: где, почему и откуда дальше. Зеркало, отдавшее индекс, но не
//!   файл, не держит машину: пробуется следующее предложение.
//! * `sysupdate file` — то же самое с флешки, без сети.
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
//!
//! # Язык и ход работы (03.12)
//!
//! Роман: «`sysupdate apply` — просто повисает экран и потом пишет
//! по-английски». Теперь всё, что программа говорит человеку, — по-русски
//! (язык системы; другого в ней пока нет), а ход скачивания и записи в слот
//! идёт одной строкой, переписываемой через `\r`: проценты и этап. Запись в
//! слот ядро делает в своей задаче (`UPDATE_START`), программа только
//! спрашивает, где оно (`UPDATE_STATUS`), — стол при этом живой. О том же
//! программа сообщает ядру (`UPDATE_REPORT`), и «Параметры» показывают
//! проверку, скачивание и запись тем же прогрессом, что и терминал.

#![no_std]
#![no_main]

use osupdate::drivers::{self, Catalogue};
use osupdate::index::{self, Index};
use osupdate::keys::{self, Trusted};
use user_progs::{
    Args, ERR_UPDATE_REFUSED, FileWriter, Line, close, config_path, error, exit, http, open,
    println, read, sleep_ms, time_now, uid, update_report, update_start, update_status,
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
        "install" => exit(install(argument)),
        "driver" => exit(driver(argument, args.get(3))),
        "drivers" => exit(keep_catalogue(argument)),
        "file" => exit(match argument {
            Some(path) => from_file(path),
            None => {
                usage();
                2
            }
        }),
        _ => {
            usage();
            exit(2);
        }
    }
}

fn usage() {
    println("использование: sysupdate check|get|install [путь в репозитории]");
    println("               sysupdate apply [файл]");
    println("               sysupdate driver vvvv:dddd [путь в репозитории]");
    println("               sysupdate drivers [путь в репозитории]");
    println("               sysupdate file <файл.fpk>   обновление без сети (с флешки)");
    println("  check — есть ли обновление; install — скачать и установить;");
    println("  серверы перечислены в /etc/update.cfg или в умолчаниях образа");
}

/// Сказать ядру, что делает программа (`UPDATE_REPORT`): «Параметры»
/// показывают это человеку. Отказ (не root, старое ядро) — не ошибка
/// программы: терминал всё равно видит то же самое.
fn report(phase: &str, version: &str, size: u64, error: &str) {
    let mut text = Text::new();
    let _ = text.push("phase=")
        && text.push(phase)
        && text.push("\tversion=")
        && text.push(version)
        && text.push("\tsize=")
        && text.push_u64(size)
        && text.push("\terror=")
        && text.push(error);
    let _ = update_report(text.as_str());
}

/// Ход скачивания для «Параметров».
fn report_bytes(done: u64, total: u64) {
    let mut text = Text::new();
    let _ = text.push("phase=downloading\tdone=") && text.push_u64(done) && text.push("\ttotal=") && text.push_u64(total);
    let _ = update_report(text.as_str());
}

/// Строка хода, переписываемая на месте: `\r`, текст, стереть хвост.
fn progress_line(line: &mut Line) {
    line.str("\x1b[K").send();
}

/// Мегабайты для человека: целые, но не ноль у непустого.
fn mib(bytes: u64) -> u64 {
    if bytes == 0 { 0 } else { (bytes / (1024 * 1024)).max(1) }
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

    fn push_u64(&mut self, mut value: u64) -> bool {
        let mut digits = [0u8; 20];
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
            .str("sysupdate: нет ")
            .str(CONFIG)
            .str(" ни в /etc, ни в умолчаниях образа")
            .end();
        return None;
    };
    let mut text = read_config(path.as_str())?;
    // 14.12: a copy of an older image's defaults in /etc (only the official
    // repositories, our server first) is not the person's choice - the new
    // order of the image (GitHub first) wins over it.
    if path.as_str().starts_with(user_progs::CONFIG_ETC) && osupdate::servers::is_stock(text) {
        let mut stock = user_progs::Path::from(user_progs::CONFIG_DEFAULTS)?;
        if stock.join(CONFIG) {
            if let Some(defaults) = read_config(stock.as_str()) {
                Line::new()
                    .str("sysupdate: ")
                    .str(path.as_str())
                    .str(" повторяет старые умолчания — порядок серверов из ")
                    .str(stock.as_str())
                    .end();
                text = defaults;
            }
        }
    }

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
                        error("sysupdate: строк server= больше, чем помещается в список\n");
                        continue;
                    }
                    let entry = &mut out.list[out.len];
                    entry.base.len = 0;
                    if !entry.base.push(value) {
                        error("sysupdate: адрес репозитория слишком длинный\n");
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
            error("sysupdate: путь в репозитории слишком длинный\n");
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
        error("sysupdate: в настройках нет ни одной строки server=\n");
        return None;
    }
    for index in 0..out.len {
        Line::new()
            .str("sysupdate: репозиторий ")
            .str(out.list[index].base.as_str())
            .end();
    }
    Some(out)
}

/// Прочитать файл настроек в общий буфер.
fn read_config(path: &str) -> Option<&'static str> {
    let fd = open(path);
    if fd < 0 {
        Line::to_log().str("sysupdate: не прочитать ").str(path).end();
        return None;
    }
    // SAFETY: статик читается и разбирается только здесь, и только этой задачей:
    // программа однопоточная, а до второй копии себя ей не дотянуться.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(SCRATCH) };
    let got = read(fd, buffer);
    close(fd);
    if got <= 0 {
        error("sysupdate: файл настроек пуст\n");
        return None;
    }
    match core::str::from_utf8(&buffer[..got as usize]) {
        Ok(text) => Some(text),
        Err(_) => {
            error("sysupdate: файл настроек — не текст\n");
            None
        }
    }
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
        error("sysupdate: ca.pem — не текст\n");
        return None;
    };
    // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
    let der = unsafe { &mut *core::ptr::addr_of_mut!(CA_DER) };
    match x509::Store::parse_pem(text, der) {
        Ok(store) if store.is_empty() => {
            error("sysupdate: в ca.pem нет ни одного сертификата\n");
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
#[derive(Clone, Copy)]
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
    const EMPTY: Self = Self { version: [0; 32], version_len: 0, file: [0; 64], file_len: 0, size: 0, sha256: [0; 32], server: 0 };

    fn version(&self) -> &str {
        // SAFETY: копировалось из `&str`.
        unsafe { core::str::from_utf8_unchecked(&self.version[..self.version_len]) }
    }

    fn file(&self) -> &str {
        // SAFETY: копировалось из `&str`.
        unsafe { core::str::from_utf8_unchecked(&self.file[..self.file_len]) }
    }

    /// Тот же самый файл (14.12): версия, имя, размер и SHA-256 из
    /// подписанного индекса. Такие предложения — зеркала друг друга: хеш
    /// проверяется по подписанному, и откуда приехал кусок, неважно.
    fn same_file(&self, other: &Self) -> bool {
        self.version() == other.version() && self.file() == other.file() && self.size == other.size && self.sha256 == other.sha256
    }
}

/// Все годные предложения — по одному с репозитория, в порядке `update.cfg`.
struct Offers {
    list: [Offer; MAX_SERVERS],
    len: usize,
}

impl Offers {
    /// Номера предложений от лучшего (14.12): версия выше — раньше, при
    /// равных — как в `update.cfg` (сортировка устойчивая).
    fn ranked(&self) -> [usize; MAX_SERVERS] {
        let mut order = [0usize; MAX_SERVERS];
        for (at, slot) in order.iter_mut().enumerate().take(self.len) {
            *slot = at;
        }
        for at in 1..self.len {
            let mut j = at;
            while j > 0 && osupdate::newer(self.list[order[j]].version(), self.list[order[j - 1]].version()) {
                order.swap(j, j - 1);
                j -= 1;
            }
        }
        order
    }

    fn best(&self) -> &Offer {
        &self.list[self.ranked()[0]]
    }
}

/// Спросить **все** репозитории и собрать их предложения (14.12).
///
/// Раньше бралось первое ответившее, и машина, у которой первым стоял
/// медленный сервер, качала с него, даже когда второй отдавал то же быстрее.
/// Теперь индекс спрашивается у каждого: лучшее предложение — самая новая
/// версия (при равных — первый по списку), а все, кто предлагает тот же файл,
/// становятся зеркалами для загрузки.
///
/// Порядок обязателен: **сначала подпись, потом содержимое**. Разобрать сначала,
/// а проверить потом — значит принять решение по неподписанным данным и
/// объяснять потом, почему машина полезла качать файл, которого никто не
/// подписывал.
fn offers(servers: &Servers, trust: &mut Option<http::Trust<'static>>) -> Option<Offers> {
    let trusted = trusted_keys()?;
    let mut out = Offers { list: [Offer::EMPTY; MAX_SERVERS], len: 0 };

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

        // Выпуск отозван подписанным индексом: не предлагаем и не качаем.
        if parsed.revoked(image.version) {
            Line::to_log().str("sysupdate: версия ").str(image.version).str(" отозвана сервером обновлений — пропускаем").end();
            continue;
        }

        let mut offer = Offer { size: image.size, sha256: image.sha256, server: index, ..Offer::EMPTY };
        if image.version.len() > offer.version.len() || image.file.len() > offer.file.len() {
            error("sysupdate: запись индекса слишком длинная, чтобы быть настоящей\n");
            continue;
        }
        offer.version_len = image.version.len();
        offer.version[..offer.version_len].copy_from_slice(image.version.as_bytes());
        offer.file_len = image.file.len();
        offer.file[..offer.file_len].copy_from_slice(image.file.as_bytes());
        Line::new()
            .str("sysupdate: в репозитории ")
            .str(server.base.as_str())
            .str(" — FossAi ")
            .str(offer.version())
            .str(", ")
            .num(mib(offer.size))
            .str(" МБ")
            .end();
        out.list[out.len] = offer;
        out.len += 1;
    }

    if out.len == 0 {
        println("sysupdate: ни один репозиторий не ответил — проверить обновления не удалось");
        return None;
    }
    if servers.len > 1 {
        let best = out.best();
        Line::new()
            .str("sysupdate: выбрано FossAi ")
            .str(best.version())
            .str(" из ")
            .str(servers.list[best.server].base.as_str())
            .str(" (ответили ")
            .num(out.len as u64)
            .str(" из ")
            .num(servers.len as u64)
            .str(")")
            .end();
    }
    Some(out)
}

/// Подписанный файл репозитория: имена двух файлов и как считать хеш.
struct SignedFiles {
    /// Как файл называется в строках журнала, в родительном падеже:
    /// «индекса», «каталога драйверов».
    what: &'static str,
    file: &'static str,
    signature: &'static str,
    digest: fn(&[u8]) -> [u8; 32],
}

const INDEX_FILES: SignedFiles = SignedFiles {
    what: "индекса",
    file: "index",
    signature: "index.sig",
    digest: index::digest,
};

const CATALOGUE_FILES: SignedFiles = SignedFiles {
    what: "каталога драйверов",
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
        Line::to_log().str("sysupdate: ").str(files.signature).str(" — не текст").end();
        return None;
    };
    let Some(signature) = index::parse_signature(signature_text) else {
        Line::to_log()
            .str("sysupdate: в ")
            .str(files.signature)
            .str(" нет подписи ed25519")
            .end();
        return None;
    };

    // Строки отказа и согласия — одной записью: стенд ищет их целиком, а
    // вывод служб и оболочки идёт в ту же линию вперемежку.
    let digest = (files.digest)(text.as_bytes());
    if !trusted.verifies(&digest, &signature) {
        Line::to_log()
            .str("sysupdate: подпись ")
            .str(files.what)
            .str(" не совпадает ни с одним доверенным ключом")
            .end();
        return None;
    }
    Line::new().str("sysupdate: подпись ").str(files.what).str(" верна — ключ из доверенных").end();
    Some(text)
}

/// Прочитать `/os-keys` — те же ключи, которыми ядро проверяет контейнер.
fn trusted_keys() -> Option<Trusted> {
    let fd = open(KEYS);
    if fd < 0 {
        Line::to_log()
            .str("sysupdate: система не доверяет ни одному ключу обновлений (нет ")
            .str(KEYS)
            .str(") — отказ")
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
            error("sysupdate: /os-keys — не текст\n");
            return None;
        }
    };
    let trusted = Trusted::parse(text);
    if trusted.is_empty() {
        error("sysupdate: в /os-keys нет ни одного годного ключа — отказ\n");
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
            error("sysupdate: индекс — не текст\n");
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
        error("sysupdate: путь слишком длинный\n");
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
                    .str(" больше, чем система согласна прочитать")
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
    line.str("sysupdate: ").str(name).str(": ").str(err.text_ru());
    if let http::Error::Status(code) = err {
        line.str(" (").signed(i64::from(code)).str(")");
    }
    if let http::Error::Short { got, want } = err {
        line.str(" (")
            .signed(got as i64)
            .str(" из ")
            .signed(want as i64)
            .str(" байт)");
    }
    // TLS names its exact step in its own words: they are kept.
    if let http::Error::Tls(_) = err {
        line.str(": ").str(err.text());
    }
    line.end();
}

/// Собрать всё, что нужно для похода в сеть: список серверов и доверие.
fn prepare(path: Option<&str>) -> Option<(Servers, Option<http::Trust<'static>>)> {
    let servers = servers(path)?;
    let roots = trusted_roots();
    let trust = roots.map(|roots| {
        println("sysupdate: https доступен, корни сертификатов — из ca.pem");
        // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
        let buffers = unsafe { &mut *core::ptr::addr_of_mut!(TLS_IO) };
        // Часы нужны, чтобы проверять сроки действия сертификатов. Ноль
        // означает «часы неизвестны», и тогда сроки не проверяются — сказать об
        // этом надо вслух, а не молча пропустить проверку.
        let now = time_now() as i64;
        if now == 0 {
            println("sysupdate: система не знает даты — сроки сертификатов не проверяются");
        }
        http::Trust { buffers, roots, now }
    });
    if trust.is_none() {
        println("sysupdate: нет ca.pem — репозитории по https пропускаются");
    }
    Some((servers, trust))
}

/// `check`: что предлагает сервер и новее ли оно нашего.
fn check(path: Option<&str>) -> i64 {
    report("checking", "", 0, "");
    let Some((servers, mut trust)) = prepare(path) else {
        report("failed", "", 0, "Нет настроек серверов обновлений (update.cfg)");
        return 1;
    };
    let Some(offers) = offers(&servers, &mut trust) else {
        report("failed", "", 0, "Не удалось связаться с сервером обновлений");
        return 1;
    };
    let offer = offers.best();

    Line::new()
        .str("sysupdate: сервер предлагает FossAi ")
        .str(offer.version())
        .str(" для ")
        .str(ARCH)
        .str(", ")
        .num(mib(offer.size))
        .str(" МБ")
        .end();

    match installed_version() {
        Some(installed) => {
            let have = installed.as_str();
            Line::new()
                .str("sysupdate: установлена FossAi ")
                .str(have)
                .end();
            if osupdate::newer(offer.version(), have) {
                println("sysupdate: это новее — скачать и установить: sysupdate install");
                report("found", offer.version(), offer.size, "");
                0
            } else {
                // Не ошибка: «новее ничего нет» — это нормальный, самый частый
                // ответ. Код возврата всё-таки отличается от нуля, потому что
                // спрашивать об этом будет не только человек.
                println("sysupdate: новее ничего нет — система обновлена");
                report("uptodate", have, 0, "");
                3
            }
        }
        None => {
            // Версии своей системы не знаем — значит сравнивать не с чем.
            // Ставить в таком состоянии нельзя: запрет отката держится именно на
            // этом сравнении, и «версия неизвестна, ставим что дают» открыло бы
            // ровно ту дверь, которую он закрывает.
            println("sysupdate: система не знает своей версии (/os-release) — отказ");
            report("failed", "", 0, "Система не знает своей версии (/os-release)");
            1
        }
    }
}

/// `get`: скачать и проверить, ничего не устанавливая.
fn get(path: Option<&str>) -> i64 {
    match fetch_update(path) {
        Ok(_) => {
            println("sysupdate: установить в свободный слот: sysupdate apply");
            0
        }
        Err(code) => code,
    }
}

/// `install`: проверить, скачать и записать в свободный слот одной командой
/// (03.12) — «Скачать и установить» в «Параметрах» зовёт именно её.
fn install(path: Option<&str>) -> i64 {
    match fetch_update(path) {
        Ok(()) => apply(CACHE_FILE),
        Err(code) => code,
    }
}

/// Найти обновление, скачать и сверить его — общее у `get` и `install`.
/// `Err` — код возврата программы (3 — новее ничего нет).
fn fetch_update(path: Option<&str>) -> Result<(), i64> {
    if uid() != 0 {
        println("sysupdate: скачивать обновления может только root");
        return Err(1);
    }
    report("checking", "", 0, "");
    let Some((servers, mut trust)) = prepare(path) else {
        report("failed", "", 0, "Нет настроек серверов обновлений (update.cfg)");
        return Err(1);
    };
    let Some(offers) = offers(&servers, &mut trust) else {
        report("failed", "", 0, "Не удалось связаться с сервером обновлений");
        return Err(1);
    };
    let Some(installed) = installed_version() else {
        println("sysupdate: система не знает своей версии (/os-release) — отказ");
        report("failed", "", 0, "Система не знает своей версии (/os-release)");
        return Err(1);
    };
    let best = offers.best();
    if !osupdate::newer(best.version(), installed.as_str()) {
        Line::new()
            .str("sysupdate: сервер предлагает ")
            .str(best.version())
            .str(", а установлена ")
            .str(installed.as_str())
            .end();
        println("sysupdate: новее ничего нет — делать нечего");
        report("uptodate", installed.as_str(), 0, "");
        return Err(3);
    }

    // Каталог заводится молча: он мог остаться от прошлого раза, и это не
    // ошибка. Отсутствие каталога — тоже: раздел состояния мог быть создан
    // установщиком без него.
    let _ = user_progs::mkdir(CACHE_DIR, 0o755);
    let _ = user_progs::mkdir(CACHE_UPDATES, 0o755);

    // Предложения — от лучшего. Образ берётся у всех репозиториев, которые
    // предлагают **тот же** файл (хеш из подписанного индекса); не отдали его
    // ни одни — следующее предложение, если оно ещё новее установленного
    // (14.12: сервер, отдающий индекс, но не файл, больше не держит машину).
    let order = offers.ranked();
    let mut reason = "Загрузка не удалась ни с одного сервера обновлений";
    for rank in 0..offers.len {
        let offer = &offers.list[order[rank]];
        if order[..rank].iter().any(|earlier| offers.list[*earlier].same_file(offer)) {
            continue;
        }
        if !osupdate::newer(offer.version(), installed.as_str()) {
            break;
        }
        if rank > 0 {
            Line::new().str("sysupdate: пробуем следующее предложение: FossAi ").str(offer.version()).end();
        }
        let mut mirrors = [0usize; MAX_SERVERS];
        let mut count = 0;
        for other in &offers.list[..offers.len] {
            if other.same_file(offer) {
                mirrors[count] = other.server;
                count += 1;
            }
        }
        report("downloading", offer.version(), offer.size, "");
        match download(&servers, &mirrors[..count], offer.file(), offer.size, &offer.sha256, &SYSTEM_TARGET, &mut trust, true) {
            Ok(()) => {
                Line::new()
                    .str("sysupdate: скачано и проверено: FossAi ")
                    .str(offer.version())
                    .str(" → ")
                    .str(CACHE_FILE)
                    .end();
                report("verifying", offer.version(), offer.size, "");
                return Ok(());
            }
            Err(Failure::Fatal(why)) => {
                report("failed", offer.version(), offer.size, why);
                return Err(1);
            }
            Err(Failure::Mirrors(why)) => {
                Line::to_log()
                    .str("sysupdate: FossAi ")
                    .str(offer.version())
                    .str(" не скачать ни с одного зеркала: ")
                    .str(why)
                    .end();
                reason = why;
            }
        }
    }
    report("failed", best.version(), best.size, reason);
    Err(1)
}

/// Куда кладётся скачиваемое (14.12): готовый файл, недокачанная часть и
/// записка о том, какой файл качается (имя, размер, SHA-256), — по ней часть
/// докачивается только тем же файлом.
struct Target {
    file: &'static str,
    part: &'static str,
    want: &'static str,
}

const SYSTEM_TARGET: Target = Target {
    file: CACHE_FILE,
    part: "/var/cache/updates/system.fpk.part",
    want: "/var/cache/updates/system.fpk.want",
};

const DRIVER_TARGET: Target = Target {
    file: DRIVER_FILE,
    part: "/var/cache/drivers/driver.fpk.part",
    want: "/var/cache/drivers/driver.fpk.want",
};

/// Чем кончилась загрузка, если не удалась.
enum Failure {
    /// Дальше пробовать бессмысленно: место на диске кончилось, файл не
    /// записать.
    Fatal(&'static str),
    /// Ни одно зеркало не отдало файл; недокачанное осталось на диске, и
    /// следующая попытка (или следующее предложение) продолжит.
    Mirrors(&'static str),
}

/// Сколько попыток подряд без единого нового байта, прежде чем сдаться.
const MAX_IDLE: u32 = 10;

/// Сколько попыток всего — предел на случай зеркала, которое каждый раз
/// отдаёт немного и замолкает.
const MAX_ATTEMPTS: u32 = 400;

/// Пауза перед повтором: после обрыва посреди тела — секунда (зеркало живое,
/// замолчало соединение), без продвижения — 2, 4, 8, 16, 30 секунд.
fn backoff_ms(idle: u32) -> u64 {
    if idle == 0 { 1_000 } else { ((1u64 << idle.min(5)) * 1_000).min(30_000) }
}

/// Скачать файл репозитория в `target.file` и сверить с подписанной записью.
///
/// Размер и SHA-256 — из подписанного индекса или каталога. Качается с
/// `mirrors` (номера в `servers`, по порядку), с докачкой (14.12): обрыв,
/// молчание сервера, сброс — недокачанное остаётся в `target.part`, и
/// следующий запрос идёт с `Range` с того же места; зеркало, которое не
/// продвигается, уступает следующему. Не сошлось с хешем — файл убирается:
/// оставленный, он выглядел бы как готовая загрузка. `tell` — сообщать ход
/// ядру для «Параметров» (образ системы; драйверы качает служба, не человек).
#[allow(clippy::too_many_arguments)]
fn download(
    servers: &Servers,
    mirrors: &[usize],
    file: &str,
    size: u64,
    sha256: &[u8; 32],
    target: &Target,
    trust: &mut Option<http::Trust<'static>>,
    tell: bool,
) -> Result<(), Failure> {
    match download_once(servers, mirrors, file, size, sha256, target, trust, tell) {
        Ok(()) => Ok(()),
        Err(Once::Failed(failure)) => Err(failure),
        Err(Once::Corrupt(false)) => Err(Failure::Mirrors(CORRUPT)),
        // The part kept from before did not add up with what came now: once
        // more from the very first byte, the leftovers out of the way.
        Err(Once::Corrupt(true)) => {
            println("sysupdate: недокачанная часть оказалась испорчена — качаю файл заново целиком");
            match download_once(servers, mirrors, file, size, sha256, target, trust, tell) {
                Ok(()) => Ok(()),
                Err(Once::Failed(failure)) => Err(failure),
                Err(Once::Corrupt(_)) => Err(Failure::Mirrors(CORRUPT)),
            }
        }
    }
}

const CORRUPT: &str = "Скачанный файл не совпал с контрольной суммой — загрузка испорчена";

/// Чем кончилась одна загрузка, если не удалась: обычный отказ или «хеш
/// целого файла не сошёлся» (`true` — часть была с прошлого раза).
enum Once {
    Failed(Failure),
    Corrupt(bool),
}

impl From<Failure> for Once {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

#[allow(clippy::too_many_arguments)]
fn download_once(
    servers: &Servers,
    mirrors: &[usize],
    file: &str,
    size: u64,
    sha256: &[u8; 32],
    target: &Target,
    trust: &mut Option<http::Trust<'static>>,
    tell: bool,
) -> Result<(), Once> {
    let mut want = Text::new();
    let noted = want.push("file=")
        && want.push(file)
        && want.push("\nsize=")
        && want.push_u64(size)
        && want.push("\nsha256=")
        && push_hex(&mut want, sha256)
        && want.push("\n");
    if !noted || mirrors.is_empty() {
        return Err(Failure::Mirrors("Адрес файла обновления слишком длинный").into());
    }

    let mut hasher = fpk::Hasher::new();
    let Some(mut have) = resume_part(target, want.as_str(), size, &mut hasher) else {
        return Err(Failure::Fatal("Не удалось записать файл на диск (/var)").into());
    };
    let resumed = have > 0;
    let fd = user_progs::open_write(target.part, true, false);
    if fd < 0 || user_progs::seek(fd, have as i64, user_progs::SEEK_SET) != have as i64 {
        close(fd);
        Line::to_log().str("sysupdate: не записать ").str(target.part).end();
        return Err(Failure::Fatal("Не удалось записать файл на диск (/var)").into());
    }
    // Места — сколько осталось докачать и ещё мегабайт: узнать это до
    // загрузки дешевле, чем после двадцати минут сети.
    if let Some(free) = free_bytes(target.part) {
        if free < size.saturating_sub(have) + 1024 * 1024 {
            close(fd);
            Line::new()
                .str("sysupdate: на разделе состояния свободно ")
                .num(mib(free))
                .str(" МБ, а нужно ")
                .num(mib(size.saturating_sub(have)) + 1)
                .end();
            return Err(Failure::Fatal("Не хватает места на диске для загрузки").into());
        }
    }

    {
        let mut line = Line::new();
        line.str("sysupdate: скачивание ").str(file).str(" (").num(mib(size)).str(" МБ");
        if have > 0 {
            line.str(", докачка с ").num(have).str(" байт");
        }
        line.str(")").end();
    }

    // SAFETY: статик принадлежит этой задаче: программа однопоточная, и буфер
    // нужен только на время этой загрузки.
    let mut output = FileWriter::new(fd, unsafe { &mut *core::ptr::addr_of_mut!(OUTPUT) });
    let mut at = 0usize;
    let mut dead = [false; MAX_SERVERS];
    let mut idle = 0u32;
    let mut attempts = 0u32;
    let mut last: &'static str = "Загрузка оборвалась: сервер обновлений не отвечает";
    // Ход — строкой, переписываемой на месте (03.12), на каждый новый
    // процент: молчащая на десять минут программа неотличима от повисшей.
    let mut shown = u64::MAX;

    while have < size {
        let Some(pos) = (0..mirrors.len()).map(|step| (at + step) % mirrors.len()).find(|pos| !dead[*pos]) else {
            close(fd);
            return Err(Failure::Mirrors(last).into());
        };
        at = pos;
        let server = &servers.list[mirrors[pos]];
        let mut url = Text::new();
        if !server.url(file, &mut url) {
            dead[pos] = true;
            last = "Адрес файла обновления слишком длинный";
            continue;
        }
        attempts += 1;
        let from = have;
        let mut sink_failed = false;
        let result = with_buffers(|io| {
            http::get_from(url.as_str(), from, size, trust.as_mut(), io, &mut |chunk: &[u8]| {
                // Хеш считается **по дороге**, а не по записанному файлу:
                // второй проход означал бы прочитать сотни мегабайт ещё раз.
                hasher.update(chunk);
                if !output.push(chunk) {
                    sink_failed = true;
                    return false;
                }
                have += chunk.len() as u64;
                let percent = if size == 0 { 100 } else { have.min(size) * 100 / size };
                if percent != shown {
                    shown = percent;
                    progress_line(
                        Line::new()
                            .str("\rСкачивание: ")
                            .num(percent)
                            .str("% (")
                            .num(have / (1024 * 1024))
                            .str(" из ")
                            .num(mib(size))
                            .str(" МБ)"),
                    );
                    if tell {
                        report_bytes(have, size);
                    }
                }
                true
            })
        });
        // What came is on the disk before anything else: the part is exactly
        // `have` bytes long whatever happens next.
        if !output.flush() {
            sink_failed = true;
        }
        if sink_failed {
            println("");
            close(fd);
            let _ = user_progs::remove(target.part);
            let _ = user_progs::remove(target.want);
            println("sysupdate: запись в /var не удалась — хватает ли места на диске?");
            return Err(Failure::Fatal("Не хватает места на диске для загрузки").into());
        }
        let err = match result {
            Ok(_) if have == size => break,
            // The server's whole answer ended before the file did.
            Ok(_) => http::Error::Short { got: have, want: size },
            Err(err) => err,
        };
        // The progress line ends here: what follows starts on a line of its own.
        println("");

        if err == http::Error::RangeIgnored {
            Line::to_log()
                .str("sysupdate: ")
                .str(server.base.as_str())
                .str(" не умеет докачку (на Range ответил 200) — файл заново с начала")
                .end();
            if user_progs::seek(fd, 0, user_progs::SEEK_SET) != 0 {
                close(fd);
                return Err(Failure::Fatal("Не удалось записать файл на диск (/var)").into());
            }
            hasher = fpk::Hasher::new();
            have = 0;
            shown = u64::MAX;
            if attempts >= MAX_ATTEMPTS {
                close(fd);
                return Err(Failure::Mirrors(last).into());
            }
            continue;
        }

        let moved = have > from;
        last = match err {
            http::Error::Status(_) => "Сервер обновлений отказал в загрузке файла",
            http::Error::Tls(_) => "Не удалось установить защищённое соединение с сервером",
            _ => "Загрузка оборвалась: сервер обновлений не отвечает",
        };
        {
            let mut line = Line::to_log();
            line.str("sysupdate: загрузка прервалась на ")
                .num(have)
                .str(" байт из ")
                .num(size)
                .str(" (")
                .num(if size == 0 { 100 } else { have * 100 / size })
                .str("%): ")
                .str(err.text_ru());
            if let http::Error::Status(code) = err {
                line.str(" (").signed(i64::from(code)).str(")");
            }
            line.str(" — ").str(server.base.as_str()).end();
        }
        if !err.is_transient() {
            // «No such file», a refused certificate, a wrong part: asking
            // this mirror again changes nothing.
            dead[pos] = true;
            at = pos + 1;
            Line::to_log().str("sysupdate: этот файл у ").str(server.base.as_str()).str(" больше не спрашиваем").end();
            continue;
        }
        if moved {
            idle = 0;
        } else {
            // A mirror that gave nothing this time makes way for the next one.
            idle += 1;
            at = pos + 1;
        }
        if idle >= MAX_IDLE || attempts >= MAX_ATTEMPTS {
            close(fd);
            Line::to_log()
                .str("sysupdate: попыток без продвижения: ")
                .num(u64::from(idle))
                .str(" — сдаюсь; скачанные ")
                .num(have)
                .str(" байт остаются, следующий запуск докачает")
                .end();
            return Err(Failure::Mirrors(last).into());
        }
        let wait = backoff_ms(idle);
        let next = (0..mirrors.len()).map(|step| (at + step) % mirrors.len()).find(|pos| !dead[*pos]).unwrap_or(pos);
        Line::to_log()
            .str("sysupdate: повтор через ")
            .num(wait / 1000)
            .str(" с: докачка с ")
            .num(have)
            .str(" байт, ")
            .str(servers.list[mirrors[next]].base.as_str())
            .end();
        if tell {
            report_bytes(have, size);
        }
        sleep_ms(wait);
    }
    println("");
    close(fd);

    if hasher.finish() != *sha256 {
        // Подпись контейнера проверит ядро (или `pkg` у драйвера), но сказать
        // об этом надо здесь и сейчас: хеш из **подписанного** индекса не
        // сошёлся, значит по дороге приехало не то, что выложили.
        println("sysupdate: скачанное не сходится с SHA-256 из подписанного индекса");
        let _ = user_progs::remove(target.part);
        let _ = user_progs::remove(target.want);
        return Err(Once::Corrupt(resumed));
    }
    let _ = user_progs::remove(target.file);
    if user_progs::rename(target.part, target.file) < 0 {
        Line::to_log().str("sysupdate: не переименовать ").str(target.part).str(" в ").str(target.file).end();
        return Err(Failure::Fatal("Не удалось записать файл на диск (/var)").into());
    }
    let _ = user_progs::remove(target.want);
    Ok(())
}

/// Недокачанная часть прошлого раза (14.12): если записка рядом называет
/// **тот же** файл (имя, размер, SHA-256), часть перечитывается с диска в
/// `hasher` и загрузка продолжается с её конца. Иначе часть стирается и
/// записка пишется заново. `None` — записку не записать.
fn resume_part(target: &Target, want: &str, size: u64, hasher: &mut fpk::Hasher) -> Option<u64> {
    let mut known = [0u8; 512];
    let fd = open(target.want);
    let same = fd >= 0 && {
        let got = read(fd, &mut known);
        close(fd);
        got > 0 && &known[..got as usize] == want.as_bytes()
    };
    let mut info = user_progs::Stat::default();
    let part = if user_progs::stat(target.part, &mut info) == 0 { info.size } else { 0 };
    if same && part > 0 && part <= size {
        Line::new()
            .str("sysupdate: найдена недокачанная часть: ")
            .num(mib(part))
            .str(" МБ из ")
            .num(mib(size))
            .str(" — проверяю её")
            .end();
        let fd = open(target.part);
        let mut done = 0u64;
        if fd >= 0 {
            // SAFETY: статик принадлежит этой задаче; загрузка ещё не началась.
            let buffer = unsafe { &mut *core::ptr::addr_of_mut!(OUTPUT) };
            loop {
                let got = read(fd, buffer);
                if got <= 0 {
                    break;
                }
                hasher.update(&buffer[..got as usize]);
                done += got as u64;
            }
            close(fd);
        }
        if done == part {
            Line::to_log().str("sysupdate: докачка с ").num(done).str(" байт").end();
            return Some(done);
        }
        *hasher = fpk::Hasher::new();
    }
    let _ = user_progs::remove(target.part);
    let fd = create_truncated(target.want);
    if fd < 0 {
        return None;
    }
    let ok = user_progs::write(fd, want.as_bytes()) == want.len() as i64;
    close(fd);
    ok.then_some(0)
}

/// SHA-256 шестнадцатеричными цифрами, как в индексе.
fn push_hex(out: &mut Text, bytes: &[u8]) -> bool {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        let pair = [DIGITS[usize::from(byte >> 4)], DIGITS[usize::from(byte & 15)]];
        // SAFETY: two ASCII digits.
        if !out.push(unsafe { core::str::from_utf8_unchecked(&pair) }) {
            return false;
        }
    }
    true
}

/// Свободно на томе, где лежит `path` (`SYS_MOUNTS`: точка, ФС, всего,
/// свободно). `None` — том о месте не знает.
fn free_bytes(path: &str) -> Option<u64> {
    // SAFETY: статик принадлежит этой задаче; сейчас он никем не занят.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(SCRATCH) };
    let got = user_progs::mounts(buffer);
    if got <= 0 {
        return None;
    }
    let text = core::str::from_utf8(&buffer[..(got as usize).min(buffer.len())]).ok()?;
    let mut best: Option<(usize, u64)> = None;
    for line in text.lines() {
        let mut fields = line.split('\t');
        let (Some(point), Some(_), Some(_), Some(free)) = (fields.next(), fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let inside = point == "/" || path == point || (path.starts_with(point) && path.as_bytes().get(point.len()) == Some(&b'/'));
        let Ok(free) = free.parse::<u64>() else { continue };
        if inside && best.is_none_or(|(len, _)| point.len() > len) {
            best = Some((point.len(), free));
        }
    }
    best.map(|(_, free)| free)
}

/// `driver`: скачать драйвер устройства из каталога драйверов (Д4).
///
/// Код возврата: 0 — скачан и сверен, 3 — ни один репозиторий драйвера не
/// предложил (обычный ответ, как «новее ничего нет» у `check`), 1 — отказ.
fn driver(id: Option<&str>, path: Option<&str>) -> i64 {
    if uid() != 0 {
        println("sysupdate: скачивать драйверы может только root");
        return 1;
    }
    let Some(id) = id else {
        usage();
        return 2;
    };
    let Some((vendor, device)) = fpk::parse_drive(id) else {
        Line::new().str("sysupdate: '").str(id).str("' — не vendor:device").end();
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
            .str("sysupdate: каталог предлагает ")
            .str(found.package)
            .str(" ")
            .str(found.version)
            .str(" для ")
            .str(id)
            .end();

        let _ = user_progs::mkdir(CACHE_DIR, 0o755);
        let _ = user_progs::mkdir(CACHE_DRIVERS, 0o755);
        // Пакет — у того же репозитория, что отдал подписанный каталог.
        if download(&servers, &[index], found.file, found.size, &found.sha256, &DRIVER_TARGET, &mut trust, false).is_err() {
            continue;
        }
        Line::new()
            .str("sysupdate: скачано и проверено: ")
            .str(found.package)
            .str(" ")
            .str(found.version)
            .str(" → ")
            .str(DRIVER_FILE)
            .end();
        return 0;
    }

    Line::new().str("sysupdate: ни один репозиторий не предложил драйвер для ").str(id).end();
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
        println("sysupdate: каталог драйверов сохраняет только root");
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
            Line::to_log().str("sysupdate: не записать ").str(CATALOGUE_FILE).end();
            return 1;
        }
        Line::new()
            .str("sysupdate: драйверов в каталоге для ")
            .str(ARCH)
            .str(": ")
            .num(records as u64)
            .str("; каталог сохранён в ")
            .str(CATALOGUE_FILE)
            .end();
        return 0;
    }

    println("sysupdate: ни один репозиторий не отдал каталог драйверов");
    1
}

/// `apply`: отдать файл ядру.
///
/// С 03.12 запись идёт в задаче ядра (`UPDATE_START`), а программа раз в
/// четверть секунды спрашивает, где она, и переписывает строку хода: этап и
/// проценты. Раньше вызов стоял в ядре минутами, терминал молчал, а стол
/// замирал — ядро держало замок разметки, который спрашивает панель.
fn apply(path: &str) -> i64 {
    if uid() != 0 {
        println("sysupdate: устанавливать обновления может только root");
        return 1;
    }
    Line::new().str("sysupdate: проверка ").str(path).str(" перед установкой").end();
    match update_start(path) {
        0 => {}
        user_abi::ERR_IN_PROGRESS => {
            println("sysupdate: обновление уже устанавливается");
            return 1;
        }
        user_abi::ERR_EXISTS => {
            println("sysupdate: обновление уже ждёт и будет установлено при перезагрузке (reboot)");
            return 1;
        }
        ERR_UPDATE_REFUSED => {
            Line::new().str("sysupdate: файл обновления не открыть: ").str(path).end();
            report("failed", "", 0, "Файл обновления не найден");
            return 1;
        }
        code => {
            Line::to_log().str("sysupdate: установка не началась (код ").signed(code).str(")").end();
            return 1;
        }
    }

    let mut text = [0u8; 256];
    let mut shown = (u8::MAX, u8::MAX, u32::MAX);
    loop {
        let status = update_status(&mut text);
        let phase = ((status >> 56) & 0xff) as u8;
        let part = ((status >> 48) & 0xff) as u8;
        let slot = if status & (1 << 16) != 0 { "B" } else { "A" };
        let permille = (status & 0xffff) as u32;
        let words = {
            let len = text.iter().position(|byte| *byte == 0).unwrap_or(text.len());
            core::str::from_utf8(&text[..len]).unwrap_or("")
        };
        match phase {
            user_abi::UPDATE_PHASE_PENDING => {
                // Like Windows (03.12): checked now, written into the slot
                // on the black restart screen, where nothing freezes.
                println("");
                Line::new()
                    .str("sysupdate: FossAi ")
                    .str(words)
                    .str(" проверено; обновление будет установлено при перезагрузке (в слот ")
                    .str(slot)
                    .str(")")
                    .end();
                println("sysupdate: перезагрузите компьютер (команда reboot) — установка пойдёт на экране перезагрузки");
                println("sysupdate: если новая версия не загрузится, система сама вернётся к прежней");
                return 0;
            }
            user_abi::UPDATE_PHASE_FAILED => {
                println("");
                Line::new().str("sysupdate: обновление не установлено: ").str(words).end();
                // 14.12: what to do about it, in words (the file came by hand).
                let hint = if words.contains("одпис") {
                    "файл не подписан ключом FossAi или повреждён — скачайте его со страницы выпусков GitHub заново"
                } else if words.contains("откат") {
                    "эта версия не новее установленной — нужен файл более нового выпуска"
                } else if words.contains("собрано для") {
                    "файл для другой архитектуры компьютера"
                } else if words.contains("овреждён") || words.contains("овреждена") || words.contains("не сходится") {
                    "файл повреждён — скачайте его заново и сверьте с SHA256SUMS.txt выпуска"
                } else if words.contains("пакет программы") {
                    "это пакет программы — его ставит pkg install"
                } else {
                    ""
                };
                if !hint.is_empty() {
                    Line::new().str("sysupdate: ").str(hint).end();
                }
                return 1;
            }
            user_abi::UPDATE_PHASE_WRITING => {
                let percent = permille / 10;
                if shown != (phase, part, percent) {
                    shown = (phase, part, percent);
                    progress_line(
                        Line::new()
                            .str("\rЗапись в слот ")
                            .str(slot)
                            .str(": ")
                            .str(match part {
                                0 => "образ системы",
                                1 => "ядро",
                                _ => "образ RAM-диска",
                            })
                            .str(" — ")
                            .num(u64::from(percent))
                            .str("%"),
                    );
                }
            }
            _ => {
                if shown.0 != phase {
                    shown = (phase, part, 0);
                    progress_line(Line::new().str("\rПроверка подписи обновления…"));
                }
            }
        }
        sleep_ms(250);
    }
}

/// `file`: обновление без сети (14.12).
///
/// Роман: «скачать файл с GitHub на другом компьютере на флешку, открыть его в
/// FossAi — проверилось, подготовилось и встало при перезагрузке, как по
/// сети». Здесь — всё, что можно сказать о файле до ядра: обновление ли это
/// системы (или пакет для `pkg`), для этой ли архитектуры, новее ли
/// установленной, целый ли (длина по заголовку), отозван ли (если рядом
/// лежат `index` и `index.sig` выпуска — подписанный индекс сверяется так же,
/// как при загрузке по сети). Потом файл **копируется** в
/// `/var/cache/updates/system.fpk` с ходом в процентах — флешку можно вынуть
/// до перезагрузки — и отдаётся ядру (`apply`), которое проверяет подпись
/// контейнера. Не root — просьба к ядру через «Контроль учётных записей»
/// (`update-file`), как у прочих действий администратора.
fn from_file(path: &str) -> i64 {
    if uid() != 0 {
        return ask_kernel(path);
    }
    let fd = open(path);
    if fd < 0 {
        Line::new().str("sysupdate: файл не открыть: ").str(path).end();
        report("failed", "", 0, "Файл обновления не найден");
        return 1;
    }
    let mut head = [0u8; fpk::HEADER_SIZE];
    let header = if read(fd, &mut head) == fpk::HEADER_SIZE as i64 { fpk::Header::parse(&head).ok() } else { None };
    let Some(header) = header else {
        close(fd);
        Line::new().str("sysupdate: это не файл обновления FossAi (.fpk): ").str(path).end();
        report("failed", "", 0, "Это не файл обновления FossAi");
        return 1;
    };
    if header.kind != fpk::Kind::System {
        close(fd);
        Line::new()
            .str("sysupdate: ")
            .str(path)
            .str(" — пакет программы, а не обновление системы; поставить его: pkg install ")
            .str(path)
            .end();
        report("failed", "", 0, "Это пакет программы, а не обновление системы");
        return 1;
    }

    // Версия и архитектура — из манифеста (подпись его проверит ядро).
    let mut version = Version { buffer: [0; 32], len: 0 };
    let mut arch_ok = true;
    // SAFETY: статик принадлежит этой задаче, см. пояснение в `servers`.
    let text = unsafe { &mut *core::ptr::addr_of_mut!(TEXT) };
    let length = header.manifest_len as usize;
    if length <= text.len() && user_progs::read_at(fd, header.manifest_offset(), &mut text[..length]) == length as i64 {
        if let Ok(manifest) = fpk::Manifest::parse(&header, &text[..length]) {
            if let Ok(found) = manifest.version() {
                version.len = found.len().min(version.buffer.len());
                version.buffer[..version.len].copy_from_slice(&found.as_bytes()[..version.len]);
            }
            if let Some(arch) = manifest.field("arch") {
                if arch != ARCH {
                    arch_ok = false;
                    Line::new()
                        .str("sysupdate: обновление собрано для ")
                        .str(arch)
                        .str(", а этот компьютер — ")
                        .str(ARCH)
                        .str(": нужен файл freeos-<версия>-")
                        .str(ARCH)
                        .str(".fpk")
                        .end();
                }
            }
        }
    }
    if !arch_ok {
        close(fd);
        report("failed", version.as_str(), 0, "Обновление собрано для другой архитектуры");
        return 1;
    }
    if version.len == 0 {
        close(fd);
        println("sysupdate: в описании обновления нет версии — файл повреждён");
        report("failed", "", 0, "Файл обновления повреждён");
        return 1;
    }
    let total = header.total_len();
    let mut info = user_progs::Stat::default();
    let size = if user_progs::stat(path, &mut info) == 0 { info.size } else { 0 };
    if size < total {
        close(fd);
        Line::new()
            .str("sysupdate: файл неполный: ")
            .num(size)
            .str(" байт из ")
            .num(total)
            .str(" — скачайте его заново")
            .end();
        report("failed", version.as_str(), total, "Файл обновления неполный — скачайте его заново");
        return 1;
    }
    match installed_version() {
        Some(installed) if !osupdate::newer(version.as_str(), installed.as_str()) => {
            close(fd);
            Line::new()
                .str("sysupdate: установлена FossAi ")
                .str(installed.as_str())
                .str(", а в файле ")
                .str(version.as_str())
                .str(" — откат на старую версию запрещён")
                .end();
            report("failed", version.as_str(), total, "Эта версия не новее установленной");
            return 1;
        }
        Some(_) => {}
        None => {
            close(fd);
            println("sysupdate: система не знает своей версии (/os-release) — отказ");
            return 1;
        }
    }
    Line::new()
        .str("sysupdate: в файле FossAi ")
        .str(version.as_str())
        .str(" для ")
        .str(ARCH)
        .str(", ")
        .num(mib(total))
        .str(" МБ")
        .end();

    // Индекс выпуска рядом с файлом: отзыв и SHA-256 — как при загрузке.
    let expected = match side_index(path, version.as_str()) {
        Ok(expected) => expected,
        Err(()) => {
            close(fd);
            report("failed", version.as_str(), total, "Эта версия отозвана — ставить её нельзя");
            return 1;
        }
    };

    let _ = user_progs::mkdir(CACHE_DIR, 0o755);
    let _ = user_progs::mkdir(CACHE_UPDATES, 0o755);
    report("downloading", version.as_str(), total, "");
    let digest = if path == CACHE_FILE {
        None
    } else {
        match copy_in(fd, total) {
            Ok(digest) => Some(digest),
            Err(reason) => {
                close(fd);
                report("failed", version.as_str(), total, reason);
                return 1;
            }
        }
    };
    close(fd);
    if let (Some(digest), Some((sha256, size))) = (digest, expected) {
        if digest == sha256 && size == total {
            println("sysupdate: SHA-256 файла сошёлся с подписанным индексом выпуска");
        } else {
            // The kernel still checks the signature; this only says the file
            // is not the one the release published.
            println("sysupdate: предупреждение: SHA-256 файла не совпал с индексом выпуска рядом с ним — подпись проверит ядро");
        }
    }
    report("verifying", version.as_str(), total, "");
    apply(CACHE_FILE)
}

/// Скопировать файл обновления в `/var/cache/updates/system.fpk` с ходом в
/// процентах и вернуть его SHA-256.
fn copy_in(fd: i64, total: u64) -> Result<[u8; 32], &'static str> {
    if let Some(free) = free_bytes(CACHE_UPDATES) {
        if free < total + 1024 * 1024 {
            Line::new()
                .str("sysupdate: на разделе состояния свободно ")
                .num(mib(free))
                .str(" МБ, а файлу нужно ")
                .num(mib(total) + 1)
                .end();
            return Err("Не хватает места на диске для обновления");
        }
    }
    let target = &SYSTEM_TARGET;
    let _ = user_progs::remove(target.want);
    let out = create_truncated(target.part);
    if out < 0 || user_progs::seek(fd, 0, user_progs::SEEK_SET) != 0 {
        close(out);
        return Err("Не удалось записать файл на диск (/var)");
    }
    Line::new().str("sysupdate: копирование в ").str(CACHE_FILE).end();
    let mut hasher = fpk::Hasher::new();
    // SAFETY: статики принадлежат этой задаче; сети сейчас нет.
    let buffer = unsafe { &mut *core::ptr::addr_of_mut!(OUTPUT) };
    let mut done = 0u64;
    let mut shown = u64::MAX;
    let mut failed = false;
    while done < total {
        let want = (total - done).min(buffer.len() as u64) as usize;
        let got = read(fd, &mut buffer[..want]);
        if got <= 0 {
            failed = true;
            break;
        }
        let chunk = &buffer[..got as usize];
        hasher.update(chunk);
        let mut written = 0usize;
        while written < chunk.len() {
            let wrote = user_progs::write(out, &chunk[written..]);
            if wrote <= 0 {
                break;
            }
            written += wrote as usize;
        }
        if written != chunk.len() {
            failed = true;
            break;
        }
        done += chunk.len() as u64;
        let percent = done * 100 / total.max(1);
        if percent != shown {
            shown = percent;
            progress_line(
                Line::new()
                    .str("\rКопирование: ")
                    .num(percent)
                    .str("% (")
                    .num(done / (1024 * 1024))
                    .str(" из ")
                    .num(mib(total))
                    .str(" МБ)"),
            );
            report_bytes(done, total);
        }
    }
    println("");
    close(out);
    if failed {
        let _ = user_progs::remove(target.part);
        println("sysupdate: копирование не удалось — файл не читается или на диске кончилось место");
        return Err("Не удалось скопировать файл обновления");
    }
    let _ = user_progs::remove(CACHE_FILE);
    if user_progs::rename(target.part, CACHE_FILE) < 0 {
        return Err("Не удалось записать файл на диск (/var)");
    }
    Line::new().str("sysupdate: скопировано ").num(done).str(" байт; флешку можно вынуть").end();
    Ok(hasher.finish())
}

/// `index` и `index.sig` выпуска рядом с файлом (14.12): подпись — теми же
/// ключами, что по сети. `Ok(Some((sha256, size)))` — запись этой версии для
/// этой архитектуры; `Ok(None)` — индекса нет или он о другом; `Err` — версия
/// отозвана подписанным индексом.
fn side_index(path: &str, version: &str) -> Result<Option<([u8; 32], u64)>, ()> {
    let dir = match path.rfind('/') {
        Some(0) => "/",
        Some(at) => &path[..at],
        None => ".",
    };
    let mut name = Text::new();
    let mut signature_name = Text::new();
    let separator = if dir.ends_with('/') { "" } else { "/" };
    if !(name.push(dir) && name.push(separator) && name.push("index")) || !(signature_name.push(name.as_str()) && signature_name.push(".sig")) {
        return Ok(None);
    }
    // SAFETY: статик принадлежит этой задаче; манифест из него уже прочитан.
    let text = unsafe { &mut *core::ptr::addr_of_mut!(TEXT) };
    let fd = open(name.as_str());
    if fd < 0 {
        return Ok(None);
    }
    let got = read(fd, text);
    close(fd);
    let mut signature_text = [0u8; 256];
    let fd = open(signature_name.as_str());
    if fd < 0 || got <= 0 {
        close(fd);
        println("sysupdate: рядом с файлом есть index, но нет index.sig — индекс не учитывается");
        return Ok(None);
    }
    let signature_len = read(fd, &mut signature_text);
    close(fd);
    let (Ok(index_text), Some(signature)) = (
        core::str::from_utf8(&text[..got as usize]),
        core::str::from_utf8(&signature_text[..signature_len.max(0) as usize]).ok().and_then(index::parse_signature),
    ) else {
        println("sysupdate: index рядом с файлом не разбирается — не учитывается");
        return Ok(None);
    };
    let Some(trusted) = trusted_keys() else { return Ok(None) };
    if !trusted.verifies(&index::digest(index_text.as_bytes()), &signature) {
        println("sysupdate: предупреждение: подпись index рядом с файлом не совпадает ни с одним доверенным ключом — не учитывается");
        return Ok(None);
    }
    println("sysupdate: index рядом с файлом подписан доверенным ключом");
    let Ok(parsed) = Index::parse(index_text) else { return Ok(None) };
    if parsed.revoked(version) {
        Line::new().str("sysupdate: версия ").str(version).str(" отозвана подписанным индексом — ставить её нельзя").end();
        return Err(());
    }
    match parsed.image(ARCH) {
        Ok(image) if image.version == version => Ok(Some((image.sha256, image.size))),
        Ok(image) => {
            Line::new().str("sysupdate: index рядом с файлом — о версии ").str(image.version).str(", сверка SHA-256 пропущена").end();
            Ok(None)
        }
        Err(_) => Ok(None),
    }
}

/// Буфер ответа ядра на `update-file`.
static mut KERNEL_OUT: [u8; user_abi::KERNEL_COMMAND_OUT] = [0; user_abi::KERNEL_COMMAND_OUT];

/// Не root (14.12, двойной щелчок в «Файлах»): попросить ядро запустить
/// `sysupdate file` от root. Ядро спрашивает человека за столом («Контроль
/// учётных записей») и открывает «Параметры › Обновление», где виден ход.
fn ask_kernel(path: &str) -> i64 {
    if !path.starts_with('/') {
        println("sysupdate: нужен полный путь к файлу, например /usb/freeos-0.9.1260-x86_64.fpk");
        return 2;
    }
    let mut line = Text::new();
    let quoted = path.contains(char::is_whitespace);
    let ok = line.push("update-file ")
        && (!quoted || line.push("\""))
        && line.push(path)
        && (!quoted || line.push("\""));
    if !ok {
        println("sysupdate: путь слишком длинный");
        return 2;
    }
    println("sysupdate: обновление ставит администратор — подтвердите в окне «Контроль учётных записей»");
    // SAFETY: статик принадлежит этой задаче.
    let out = unsafe { &mut *core::ptr::addr_of_mut!(KERNEL_OUT) };
    // The question stays on the screen while the program keeps asking
    // (`ui::uac`: a request nobody asked about for 3 s is dropped).
    for _ in 0..3_000 {
        let got = user_progs::kernel_command(line.as_str(), out);
        if got == user_abi::ERR_AGAIN {
            sleep_ms(200);
            continue;
        }
        if got == user_abi::ERR_PERMISSION {
            println("sysupdate: отменено — без подтверждения администратора обновление не ставится");
            return 1;
        }
        if got < 0 {
            Line::new().str("sysupdate: ядро не приняло просьбу (код ").signed(got).str(")").end();
            return 1;
        }
        let said = core::str::from_utf8(&out[..(got as usize).min(out.len())]).unwrap_or("");
        for text in said.lines() {
            println(text.trim());
        }
        return 0;
    }
    println("sysupdate: подтверждения не дождались");
    1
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
