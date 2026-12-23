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
//!   sysupdate components [--once]
//!                            скачать и поставить сетевые компоненты из
//!                            /etc/components.cfg (21.12, см. конец файла)
//!   sysupdate refresh        после обновления системы: новые версии стоящих
//!                            драйверов и программ (23.12, см. конец файла)
//! ```
//!
//! # GitHub основным, докачка (14.12)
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

/// Ход загрузки драйвера («готово<TAB>всего» байт), пока она идёт (23.12).
const DRIVER_PROGRESS: &str = "/var/lib/drvd/progress";

/// Драйверы новой версии системы, скачанные до перезагрузки (23.12): файлы
/// пакетов и `version` - для какой версии. `drvd` новой системы перекладывает
/// их в `/media` и ставит вместо стоящих; старая их не трогает - кольца
/// драйвер-хоста могут отличаться.
const DRIVERS_NEXT: &str = "/var/cache/drivers/next";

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
///
/// 64 КиБ с 22.12 (было 8): тело по HTTP читается сюда прямо из сокета, и
/// восемь килобайт на вызов — тридцать тысяч вызовов на каждые 250 МБ.
static mut SCRATCH: [u8; 64 * 1024] = [0; 64 * 1024];

/// Буфер под байты **с провода**.
///
/// Отдельный от `SCRATCH` потому, что при HTTPS их два разных потока: в этом
/// лежит зашифрованное, только что прочитанное из сокета, в том —
/// расшифрованное. При обычном HTTP он не используется вовсе. 32 КиБ с
/// 22.12 (было 4): запись TLS до 16 КиБ забирается одним вызовом.
static mut WIRE: [u8; 32 * 1024] = [0; 32 * 1024];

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
        "install" => {
            // `prefetch_drivers` reads the packages' manifests (up to 2 MiB).
            let _ = user_progs::heap_size(16 * 1024 * 1024);
            exit(install(argument))
        }
        "driver" => exit(driver(argument, args.get(3))),
        "drivers" => exit(keep_catalogue(argument)),
        // 21.12: network components (Proton, Chromium, OBS, VLC).
        // 21.12: `components accept <id>` - the licence of a non-free one.
        "components" if argument == Some("accept") => exit(components_accept(args.get(3))),
        "components" => exit(components(argument)),
        // 23.12: what the system image does not carry - driver packages, OBSOS,
        // Craft and the downloaded programs - brought to the system's release.
        "refresh" => {
            let code = refresh_installed();
            // The kernel starts one service at boot: what `want=` still waits
            // for comes after the update of what is there.
            exit(if argument == Some("--components") { components(None) } else { code })
        }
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
    println("               sysupdate components [--once]");
    println("               sysupdate components accept <компонент>  (лицензия несвободного: окно UAC)");
    println("               sysupdate refresh  (новые версии установленных драйверов и программ)");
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

impl Servers {
    /// Где у этих репозиториев лежат загружаемые программы (23.12,
    /// `osupdate::servers::tools_base`): выпуск `tools` на GitHub, каталог
    /// `tools/` на своём сервере.
    fn tools(&self) -> Servers {
        let mut out = Servers { list: [const { Server { base: Text::new() } }; MAX_SERVERS], len: 0 };
        for server in &self.list[..self.len] {
            let entry = &mut out.list[out.len];
            let mut fits = true;
            osupdate::servers::tools_base(server.base.as_str(), &mut |part| fits &= entry.base.push(part));
            if fits {
                out.len += 1;
            } else {
                entry.base.len = 0;
            }
        }
        out
    }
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

    let mut probes: [Option<Probe>; MAX_SERVERS] = [const { None }; MAX_SERVERS];
    for index in 0..servers.len {
        let server = &servers.list[index];
        let started = probe_start();
        let Some(index_text) = signed_text(server, &INDEX_FILES, &trusted, trust) else {
            probes[index] = Some(Probe::failed(started));
            continue;
        };

        let parsed = match Index::parse(index_text) {
            Ok(parsed) => parsed,
            Err(err) => {
                Line::to_log().str("sysupdate: ").str(err.text()).end();
                probes[index] = Some(Probe::refused(started, "индекс не разбирается"));
                continue;
            }
        };
        let image = match parsed.image(ARCH) {
            Ok(image) => image,
            Err(err) => {
                Line::to_log().str("sysupdate: ").str(err.text()).end();
                probes[index] = Some(Probe::refused(started, "нет образа для этой машины"));
                continue;
            }
        };
        probes[index] = Some(Probe::answered(started, image.version));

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
        save_probes(servers, &probes, None);
        println("sysupdate: ни один репозиторий не ответил — проверить обновления не удалось");
        return None;
    }
    save_probes(servers, &probes, Some(out.best().server));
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
    set_note("");
    let text = fetch_text(server, files.file, trust)?;
    // Подпись читается **после** файла и в тот же буфер нельзя: файл нужен
    // целиком, чтобы посчитать по нему хеш. Поэтому под подпись — стек: она
    // короткая, строка на 140 знаков.
    let mut signature_text = [0u8; 256];
    let signature_len = fetch_into(server, files.signature, &mut signature_text, trust)?;
    let Ok(signature_text) = core::str::from_utf8(&signature_text[..signature_len]) else {
        Line::to_log().str("sysupdate: ").str(files.signature).str(" — не текст").end();
        set_note("подпись не текст");
        return None;
    };
    let Some(signature) = index::parse_signature(signature_text) else {
        Line::to_log()
            .str("sysupdate: в ")
            .str(files.signature)
            .str(" нет подписи ed25519")
            .end();
        set_note("нет подписи");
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
        set_note("подпись не сошлась");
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
                set_note("ответ слишком большой");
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
    if let http::Error::Status(code) = err {
        set_note(&format!("{} ({code})", err.text_ru()));
    } else {
        set_note(err.text_ru());
    }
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
        Ok(version) => {
            // 23.12: драйверы новой версии - до перезагрузки: у машины, чья
            // сетевая карта живёт на пакете, после неё сети может не быть.
            prefetch_drivers(path, &version);
            apply(CACHE_FILE)
        }
        Err(code) => code,
    }
}

/// Найти обновление, скачать и сверить его — общее у `get` и `install`.
/// `Err` — код возврата программы (3 — новее ничего нет).
fn fetch_update(path: Option<&str>) -> Result<String, i64> {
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
        match download(&servers, &mirrors[..count], offer.file(), offer.size, &offer.sha256, &SYSTEM_TARGET, &mut trust, Tell::Update) {
            Ok(()) => {
                Line::new()
                    .str("sysupdate: скачано и проверено: FossAi ")
                    .str(offer.version())
                    .str(" → ")
                    .str(CACHE_FILE)
                    .end();
                report("verifying", offer.version(), offer.size, "");
                return Ok(offer.version().to_string());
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

/// Кому сообщать ход загрузки.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tell {
    /// Никому (драйвер: качает служба, не человек).
    Quiet,
    /// Ядру для «Параметров › Обновление системы» (`UPDATE_REPORT`).
    Update,
    /// Файлу состояния сетевых компонентов (21.12, `components`).
    Component,
    /// Файлу хода поиска драйвера (23.12): его показывает Диспетчер устройств.
    Driver,
}

impl Tell {
    fn progress(self, done: u64, total: u64) {
        match self {
            Self::Quiet => {}
            Self::Update => report_bytes(done, total),
            Self::Component => component_progress(done, total),
            Self::Driver => {
                let _ = write_text(DRIVER_PROGRESS, &format!("{done}\t{total}\n"));
            }
        }
    }
}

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
    tell: Tell,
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
    tell: Tell,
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
    let mut fd = user_progs::open_write(target.part, true, false);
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
    // Зеркала, ответившие на `Range` целым файлом: пока есть часть, они идут
    // последними — иначе каждый обрыв у них опять начинал бы с нуля.
    let mut no_range = [false; MAX_SERVERS];
    let mut idle = 0u32;
    let mut attempts = 0u32;
    let mut last: &'static str = "Загрузка оборвалась: сервер обновлений не отвечает";
    // Ход — строкой, переписываемой на месте (03.12), на каждый новый
    // процент: молчащая на десять минут программа неотличима от повисшей.
    let mut shown = u64::MAX;
    // Средняя скорость - в журнал по окончании (22.12, «качается минут 5»).
    let started = user_progs::uptime_ms();
    let first = have;

    while have < size {
        let alive = |pos: &usize| !dead[*pos];
        let resumable = |pos: &usize| !dead[*pos] && (have == 0 || !no_range[*pos]);
        let ring = || (0..mirrors.len()).map(|step| (at + step) % mirrors.len());
        let Some(pos) = ring().find(resumable).or_else(|| ring().find(alive)) else {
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
        let mut too_long = false;
        let result = with_buffers(|io| {
            http::get_from(url.as_str(), from, size, trust.as_mut(), io, &mut |chunk: &[u8]| {
                // Больше, чем обещал подписанный индекс, — не тот файл; лишнее
                // не пишется, и часть остаётся ровно `have` байт.
                if chunk.len() as u64 > size - have {
                    too_long = true;
                    return false;
                }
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
                    tell.progress(have, size);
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
            _ if too_long => http::Error::BadRange,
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
            no_range[pos] = true;
            // The part starts over and is cut to nothing: a longer stale tail
            // left behind would be taken for downloaded bytes next time.
            close(fd);
            fd = create_truncated(target.part);
            if fd < 0 {
                Line::to_log().str("sysupdate: не записать ").str(target.part).end();
                return Err(Failure::Fatal("Не удалось записать файл на диск (/var)").into());
            }
            // SAFETY: as above - the buffer belongs to this download.
            output = FileWriter::new(fd, unsafe { &mut *core::ptr::addr_of_mut!(OUTPUT) });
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
        // The same choice the top of the loop makes, named in the log.
        let ring = || (0..mirrors.len()).map(|step| (at + step) % mirrors.len());
        let next = ring()
            .find(|pos| !dead[*pos] && (have == 0 || !no_range[*pos]))
            .or_else(|| ring().find(|pos| !dead[*pos]))
            .unwrap_or(pos);
        Line::to_log()
            .str("sysupdate: повтор через ")
            .num(wait / 1000)
            .str(" с: докачка с ")
            .num(have)
            .str(" байт, ")
            .str(servers.list[mirrors[next]].base.as_str())
            .end();
        tell.progress(have, size);
        sleep_ms(wait);
    }
    println("");
    close(fd);
    {
        let elapsed = user_progs::uptime_ms().saturating_sub(started).max(1);
        let got = have - first;
        Line::to_log()
            .str("sysupdate: получено ")
            .num(mib(got))
            .str(" МБ за ")
            .num(elapsed / 1000)
            .str(",")
            .num(elapsed % 1000 / 100)
            .str(" с (")
            .num(got * 1000 / elapsed / 1024)
            .str(" КиБ/с)")
            .end();
    }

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
    let mut info = user_abi::Stat::default();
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
    // 23.12: `vvvv:dddd/ssss:ssss` - карта с этой подсистемой.
    let Some(fpk::Drive { vendor, device, subsystem }) = fpk::Drive::parse(id) else {
        Line::new().str("sysupdate: '").str(id).str("' — не vendor:device").end();
        return 2;
    };
    let Some((servers, mut trust)) = prepare(path) else { return 1 };
    let Some(trusted) = trusted_keys() else { return 1 };

    // 23.12: «сервер не ответил» и «драйвера в каталоге нет» - разные ответы:
    // второй служба помнит сутки, и человеку говорят разное.
    let mut answered = false;
    let mut failed = false;
    for index in 0..servers.len {
        let server = &servers.list[index];
        let Some(text) = signed_text(server, &CATALOGUE_FILES, &trusted, &mut trust) else {
            continue;
        };
        answered = true;
        let found = match Catalogue::parse(text).and_then(|catalogue| catalogue.find(vendor, device, subsystem, ARCH)) {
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
        // Прошивки, без которых пакет не встанет (23.12, `requires`): с
        // носителя, а если там нет - из этого же каталога.
        let _ = write_text(DRIVER_PROGRESS, "0\t0\n");
        let mut ready = true;
        for required in found.requires.split_whitespace() {
            if package_installed(required) || pkg_install(required) {
                continue;
            }
            let Ok(firmware) = Catalogue::parse(text).and_then(|catalogue| catalogue.package(required, ARCH)) else {
                Line::to_log().str("sysupdate: ").str(found.package).str(" требует ").str(required).str(", а в каталоге его нет").end();
                ready = false;
                break;
            };
            Line::new().str("sysupdate: сначала прошивка: ").str(firmware.package).str(" ").str(firmware.version).end();
            if download(&servers, &[index], firmware.file, firmware.size, &firmware.sha256, &DRIVER_TARGET, &mut trust, Tell::Driver).is_err()
                || !pkg_install(DRIVER_FILE)
            {
                ready = false;
                break;
            }
        }
        // Пакет — у того же репозитория, что отдал подписанный каталог.
        let got = ready && download(&servers, &[index], found.file, found.size, &found.sha256, &DRIVER_TARGET, &mut trust, Tell::Driver).is_ok();
        let _ = user_progs::remove(DRIVER_PROGRESS);
        if !got {
            failed = true;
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

    if failed {
        Line::to_log().str("sysupdate: драйвер для ").str(id).str(" есть в каталоге, но не скачался").end();
        return 1;
    }
    if !answered {
        println("sysupdate: ни один репозиторий не отдал каталог драйверов");
        return 1;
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

    let mut probes: [Option<Probe>; MAX_SERVERS] = [const { None }; MAX_SERVERS];
    for index in 0..servers.len {
        let server = &servers.list[index];
        let started = probe_start();
        let Some(text) = signed_text(server, &CATALOGUE_FILES, &trusted, &mut trust) else {
            probes[index] = Some(Probe::failed(started));
            continue;
        };
        if let Err(err) = Catalogue::parse(text) {
            Line::new().str("sysupdate: ").str(err.text()).end();
            probes[index] = Some(Probe::refused(started, "каталог драйверов не разбирается"));
            continue;
        }
        probes[index] = Some(Probe::answered(started, ""));
        save_probes(&servers, &probes, None);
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

    save_probes(&servers, &probes, None);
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

// ── Сетевые компоненты (21.12) ───────────────────────────────────────────────
//
// Proton, Chromium, OBS и VLC больше не едут в ISO: их файлы лежат в
// репозитории обновлений рядом с индексом, а подписанный каталог `components`
// (`osupdate::components`) говорит, какой файл качать и с каким SHA-256.
// Установщик пишет выбранные в `/etc/components.cfg` (`want=proton obs`);
// ядро после первой настройки и на каждой загрузке, пока есть что ставить,
// запускает `sysupdate components` (`ui::netcomp`). Он же — «Скачать» и
// «Повторить» в «Параметрах › Приложения › Сетевые компоненты».
//
// Ход работы — в `/var/lib/components/status` (строка на компонент, поля
// `ключ=значение` через табуляцию; читают «Параметры»), уведомлениями на столе
// (начало, каждые 25 %, готово, ошибка, «нет сети») и строками в журнале.
// Загрузка — тем же `download`, что у образа системы: со всех репозиториев
// `update.cfg`, с докачкой `Range` после обрыва и после перезагрузки
// (`download.part` + записка `download.want`). Файл `.fzc` разжимается в пакет
// (`fzc::Reader`, crc32 каждого куска), зависимости пакета (`requires=`, корень
// Debian) ставятся с носителя первыми, сам пакет — `pkg install`. Нет сети —
// состояние «ждёт сеть» и опрос раз в 3 с; сервер не ответил — повтор через
// 1, 2, 4… 30 мин.
//
// Механизм общий: SDK драйверов (DDK) станет ещё одной записью каталога.

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use osupdate::components as comps;

const COMP_DIR: &str = "/var/cache/components";
const COMP_CATALOGUE: &str = "/var/cache/components/catalogue";
const COMP_PACKAGE: &str = "/var/cache/components/package.fpk";
const COMP_TARGET: Target = Target {
    file: "/var/cache/components/download",
    part: "/var/cache/components/download.part",
    want: "/var/cache/components/download.want",
};
const COMP_STATE_DIR: &str = "/var/lib/components";
const COMP_STATUS: &str = "/var/lib/components/status";
const COMP_CONFIG: &str = "/etc/components.cfg";

const COMPONENT_FILES: SignedFiles = SignedFiles {
    what: "каталога компонентов",
    file: comps::FILE,
    signature: comps::SIGNATURE_FILE,
    digest: comps::digest,
};

/// Один компонент очереди и его состояние.
struct Comp {
    id: String,
    /// `queued`, `network`, `downloading`, `unpacking`, `waiting`,
    /// `installing`, `installed`, `retry`, `failed`.
    state: &'static str,
    done: u64,
    total: u64,
    title: String,
    package: String,
    version: String,
    note: String,
    /// Сдались до следующего запуска (нет в каталоге, `pkg` отказал).
    given_up: bool,
}

struct Daemon {
    /// `refresh` (23.12): стоящее старой версии качается и ставится поверх.
    update: bool,
    /// Каталог взят из постоянного выпуска `tools` (23.12) - файлы ищутся
    /// сначала там; иначе рядом с индексом, без круга повторов по пустым
    /// адресам.
    tools: bool,
    list: Vec<Comp>,
    /// Какой компонент сейчас качается (для хода загрузки).
    current: usize,
    /// Последний сообщённый процент (файл состояния и уведомления).
    shown: u64,
    /// Ступень уведомлений: 25, 50, 75 %.
    quarter: u64,
    /// Карточка о ходе загрузки (23.12): одна на программу, её же сменяет итог.
    card: Option<u32>,
}

static mut DAEMON: Option<Daemon> = None;

fn daemon() -> Option<&'static mut Daemon> {
    // SAFETY: программа однопоточная; служба одна на процесс. Ссылка берётся
    // на одно действие и не держится через вызовы (ход загрузки пишет сюда же
    // из `download`).
    unsafe { (*core::ptr::addr_of_mut!(DAEMON)).as_mut() }
}

/// Служба этого процесса (заведена в начале `components`).
fn dm() -> &'static mut Daemon {
    daemon().expect("sysupdate: служба компонентов не заведена")
}

/// Ход загрузки компонента: файл состояния на каждый процент, уведомление
/// каждые 25 %.
fn component_progress(done: u64, total: u64) {
    let Some(d) = daemon() else { return };
    let percent = if total == 0 { 100 } else { done.min(total) * 100 / total };
    if percent == d.shown {
        return;
    }
    d.shown = percent;
    let index = d.current;
    if let Some(comp) = d.list.get_mut(index) {
        comp.state = "downloading";
        comp.done = done;
        comp.total = total;
    }
    save_status(&d.list);
    // Запись в списке уведомлений обновляется на месте, карточка не всплывает.
    if percent / 5 > d.quarter && percent < 100 {
        let logged = percent / 25 != d.quarter / 5;
        d.quarter = percent / 5;
        if let Some(comp) = d.list.get(index) {
            let title = format!("Скачивается {}: {percent} %", comp.title);
            let body = format!("{} из {} МБ. Можно работать — это идёт фоном.", mib(done), mib(total));
            if let Some(card) = d.card {
                d.card = user_progs::notify_update(Some(card), true, COMP_APP, &title, &body).or(d.card);
            }
            if logged {
                Line::new().str("sysupdate: компоненты: ").str(&title).str(" — ").str(&body).end();
            }
        }
    }
}

/// Имя в шапке карточек службы.
const COMP_APP: &str = "Загружаемые программы";
/// Кнопка карточек, после которых человеку есть что сделать на странице.
const OPEN_LIST: Option<(&str, &str)> = Some(("Открыть список", "settings:components"));

/// Начало загрузки: карточка всплывает, её запись ведёт [`component_progress`].
fn notify_begin(title: &str, body: &str) {
    if let Some(d) = daemon().filter(|d| !d.update) {
        d.card = user_progs::notify_start(COMP_APP, title, body);
    }
    Line::new().str("sysupdate: компоненты: ").str(title).str(" — ").str(body).end();
}

/// Итог: на месте записи о ходе, если она была.
fn notify(title: &str, body: &str, action: Option<(&str, &str)>) {
    // `refresh` (23.12): одна карточка в начале и одна в конце на все
    // программы, а не по пять на каждую; подробности - в журнале.
    let update = daemon().is_some_and(|d| d.update);
    if !update {
        let over = daemon().and_then(|d| d.card.take());
        let _ = user_progs::notify_with(over, false, COMP_APP, title, body, action);
    }
    Line::new().str("sysupdate: компоненты: ").str(title).str(" — ").str(body).end();
}

/// Программа встала. О той, что появилась в «Пуске», стол говорит сам и с
/// кнопкой «Открыть»: запись о ходе просто уходит.
fn notify_installed(package: &str, title: &str, body: &str) {
    let launches = read_text(&format!("/var/lib/pkg/{package}.pkg"), fpk::MAX_MANIFEST).is_some_and(|text| text.lines().any(|line| line.starts_with("start=")));
    if launches {
        if let Some(card) = daemon().and_then(|d| d.card.take()) {
            user_progs::notify_close(card);
        }
        Line::new().str("sysupdate: компоненты: ").str(title).str(" — ").str(body).end();
    } else {
        notify(title, body, None);
    }
}

/// Прочитать небольшой текстовый файл целиком.
fn read_text(path: &str, limit: usize) -> Option<String> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let got = read(fd, &mut chunk);
        if got <= 0 || out.len() >= limit {
            break;
        }
        out.extend_from_slice(&chunk[..got as usize]);
    }
    close(fd);
    String::from_utf8(out).ok()
}

fn write_text(path: &str, text: &str) -> bool {
    let fd = create_truncated(path);
    if fd < 0 {
        return false;
    }
    let ok = user_progs::write(fd, text.as_bytes()) == text.len() as i64;
    close(fd);
    ok
}

/// Имена из `want=` в `/etc/components.cfg`.
///
/// Заменённые компоненты прежних выпусков (21.12: `wine` -> `proton`,
/// `comps::current_id`) читаются новым именем, и строка `want=` в файле
/// переписывается: на установленной системе, где выбрали Wine, ставится Proton.
fn wanted_ids() -> Vec<String> {
    let text = read_text(COMP_CONFIG, 8192).unwrap_or_default();
    let mut out: Vec<String> = Vec::new();
    let mut renamed = false;
    for line in text.lines() {
        if let Some(list) = line.trim().strip_prefix("want=") {
            for id in list.split([' ', ',']).filter(|id| comps::valid_id(id)) {
                let current = comps::current_id(id);
                renamed |= current != id;
                if !out.iter().any(|have| have == current) {
                    out.push(current.to_string());
                }
            }
        }
    }
    if renamed {
        let mut fixed = String::new();
        let mut written = false;
        for line in text.lines() {
            if line.trim().starts_with("want=") {
                if !written {
                    fixed.push_str(&format!("want={}\n", out.join(" ")));
                    written = true;
                }
            } else {
                fixed.push_str(line);
                fixed.push('\n');
            }
        }
        let ok = write_text(COMP_CONFIG, &fixed);
        Line::to_log().str("sysupdate: компоненты: want= ").str(&out.join(" ")).str(if ok { " (wine -> proton)" } else { " (wine -> proton, не записано)" }).end();
    }
    out
}

/// Состояние прошлого запуска: версия и имя пакета установленных.
fn load_status() -> Vec<(String, String, String, String)> {
    let text = read_text(COMP_STATUS, 16384).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let field = |key: &str| line.split('\t').find_map(|f| f.strip_prefix(key)).map(ToString::to_string);
            Some((field("id=")?, field("package=").unwrap_or_default(), field("version=").unwrap_or_default(), field("title=").unwrap_or_default()))
        })
        .collect()
}

fn clean(text: &str) -> String {
    text.chars().map(|c| if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c }).collect()
}

fn save_status(list: &[Comp]) {
    let mut text = String::new();
    for comp in list {
        text.push_str(&format!(
            "id={}\tstate={}\tdone={}\ttotal={}\ttitle={}\tpackage={}\tversion={}\tnote={}\n",
            comp.id,
            comp.state,
            comp.done,
            comp.total,
            clean(&comp.title),
            comp.package,
            clean(&comp.version),
            clean(&comp.note)
        ));
    }
    let _ = write_text(COMP_STATUS, &text);
}

/// Стоит ли пакет (`/var/lib/pkg/<имя>.pkg`).
fn package_installed(package: &str) -> bool {
    let mut info = user_abi::Stat::default();
    !package.is_empty() && user_progs::stat(&format!("/var/lib/pkg/{package}.pkg"), &mut info) == 0
}

/// `pkg install <что>`: имя (с носителя) или путь; `true` - стоит.
fn pkg_install(what: &str) -> bool {
    user_progs::wait(user_progs::spawn(&format!("/bin/pkg install {what}"))) == 0
}

/// Драйвер с закрытой частью встал (23.12): служба `drvd` запустит его сейчас,
/// а не на следующей загрузке.
fn wake_drvd(package: &str) {
    if fetch_plan(package).is_some() {
        let _ = write_text("/var/lib/drvd/ask/scan", "");
    }
}

/// Версия и SHA-256 манифеста стоящего пакета - по записи реестра (она и
/// есть манифест).
fn installed_package(package: &str) -> Option<(String, [u8; 32])> {
    let text = read_bytes(&format!("/var/lib/pkg/{package}.pkg"), fpk::MAX_MANIFEST)?;
    let head = String::from_utf8_lossy(&text[..text.len().min(1024)]);
    let version = head.lines().find_map(|line| line.trim().strip_prefix("version="))?.trim().to_string();
    Some((version, user_progs::medium::manifest_hash(&text)))
}

/// Обновление пакета уже скачано и ждёт, пока закроют программу (`pkg`,
/// 23.12)? Качать его снова незачем.
fn waits_for_close(entry: &comps::Component<'_>) -> bool {
    let Some(text) = read_bytes(&format!("/var/lib/pkg/pending/{}.manifest", entry.package), fpk::MAX_MANIFEST) else { return false };
    let mut info = user_abi::Stat::default();
    if user_progs::stat(&format!("/var/lib/pkg/pending/{}.fpk", entry.package), &mut info) != 0 {
        return false;
    }
    match entry.manifest.as_ref() {
        Some(manifest) => *manifest == user_progs::medium::manifest_hash(&text),
        None => String::from_utf8_lossy(&text).lines().any(|line| line.trim().strip_prefix("version=") == Some(entry.version)),
    }
}

/// Есть ли у машины адрес.
fn net_up() -> bool {
    // Как у `drvd` (23.12): карта, а не петля - у машины без карты ядро
    // отвечает адресом `lo`, и служба ходила по серверам вместо «нет сети».
    let mut info = user_abi::NetInfo::default();
    user_progs::netinfo(&mut info) >= 0
        && info.present != 0
        && info.mac != [0u8; 6]
        && info.address != 0
        && info.gateway != 0
        && info.address >> 24 != 127
        && info.address & 0xFF != 127
}

/// Идёт ли ещё установка программ с носителя (задача ядра `firstpkgs`):
/// пакеты компонентов стоят на корне Debian, который ставит она.
fn first_packages_running() -> bool {
    let mut buffer = alloc::vec![0u8; 64 * 1024];
    let got = user_progs::tasks(&mut buffer);
    if got <= 0 {
        return false;
    }
    let text = core::str::from_utf8(&buffer[..(got as usize).min(buffer.len())]).unwrap_or("");
    text.lines().any(|line| {
        let mut fields = line.split('\t');
        let (_, name, state) = (fields.next(), fields.next(), fields.next().unwrap_or(""));
        name == Some("firstpkgs") && !state.contains("finish") && !state.contains("exit") && !state.contains("dead")
    })
}

/// Источник байт контейнера `fzc` — файл на диске.
struct FileSource(i64);

impl fzc::Source for FileSource {
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> fzc::Result<()> {
        let mut done = 0usize;
        while done < buf.len() {
            let got = user_progs::read_at(self.0, offset + done as u64, &mut buf[done..]);
            if got <= 0 {
                return Err(fzc::Error::Io);
            }
            done += got as usize;
        }
        Ok(())
    }
}

/// Разжать `from` (`fzc`) в `to`; ход — в состояние компонента.
fn unpack(from: &str, to: &str, unpacked: u64, index: usize) -> Result<(), &'static str> {
    let fd = open(from);
    if fd < 0 {
        return Err("Скачанный файл не открывается");
    }
    let mut source = FileSource(fd);
    let mut reader = match fzc::Reader::open(&mut source, 1) {
        Ok(reader) => reader,
        Err(_) => {
            close(fd);
            return Err("Скачанный файл - не контейнер fzc");
        }
    };
    if reader.size() != unpacked {
        close(fd);
        return Err("Размер пакета не совпал с каталогом");
    }
    if let Some(free) = free_bytes(to) {
        if free < unpacked + 1024 * 1024 {
            close(fd);
            return Err("Не хватает места на диске, чтобы разжать пакет");
        }
    }
    let out = create_truncated(to);
    if out < 0 {
        close(fd);
        return Err("Не удалось записать пакет на диск (/var)");
    }
    let mut chunk = alloc::vec![0u8; reader.chunk_size() as usize];
    let mut at = 0u64;
    let mut shown = u64::MAX;
    let mut result = Ok(());
    while at < unpacked {
        let got = match reader.read_at(&mut source, at, &mut chunk) {
            Ok(got) if got > 0 => got,
            _ => {
                result = Err("Скачанный файл испорчен (crc32 куска не сошёлся)");
                break;
            }
        };
        if user_progs::write(out, &chunk[..got]) != got as i64 {
            result = Err("Запись пакета на диск не удалась - хватает ли места?");
            break;
        }
        at += got as u64;
        let percent = at * 100 / unpacked.max(1);
        if percent != shown {
            shown = percent;
            if let Some(d) = daemon() {
                if let Some(comp) = d.list.get_mut(index) {
                    comp.state = "unpacking";
                    comp.done = at;
                    comp.total = unpacked;
                }
                save_status(&d.list);
            }
        }
    }
    close(out);
    close(fd);
    if result.is_err() {
        let _ = user_progs::remove(to);
    }
    result
}

/// Зависимости пакета (`requires=`), которых ещё нет, — с носителя первыми:
/// `pkg` пакету вне носителя их не ставит.
fn install_requirements(path: &str) -> Result<(), String> {
    let fd = open(path);
    if fd < 0 {
        return Err(String::from("пакет не открывается"));
    }
    let mut head = [0u8; fpk::HEADER_SIZE];
    let header = (user_progs::read_at(fd, 0, &mut head) == fpk::HEADER_SIZE as i64).then(|| fpk::Header::parse(&head).ok()).flatten();
    let Some(header) = header else {
        close(fd);
        return Err(String::from("это не пакет .fpk"));
    };
    let len = (header.manifest_len as usize).min(fpk::MAX_MANIFEST);
    let mut manifest_bytes = alloc::vec![0u8; len];
    let got = user_progs::read_at(fd, header.manifest_offset(), &mut manifest_bytes);
    close(fd);
    if got != len as i64 {
        return Err(String::from("манифест пакета обрезан"));
    }
    let Ok(manifest) = fpk::Manifest::parse(&header, &manifest_bytes) else {
        return Err(String::from("манифест пакета не разбирается"));
    };
    for required in manifest.requires() {
        if package_installed(required) {
            continue;
        }
        Line::new().str("sysupdate: компоненты: сначала ").str(required).str(" с носителя").end();
        let code = user_progs::wait(user_progs::spawn(&format!("/bin/pkg install {required}")));
        if code != 0 {
            return Err(format!("нужен пакет {required}, его нет на носителе (pkg: {code})"));
        }
    }
    Ok(())
}

/// Код `pkg install --auto`: программа открыта, пакет отложен.
const PKG_DEFERRED: i64 = 6;

/// Чем кончилась попытка поставить компонент.
enum Outcome {
    Installed,
    /// Повторить позже (сеть, сервер).
    Retry,
    /// Не повторять до следующего запуска.
    GiveUp,
    /// Обновление скачано и встанет, когда закроют программу (23.12).
    Deferred,
}

/// Скачать, разжать и поставить один компонент.
fn process(
    index: usize,
    catalogue: &comps::Catalogue<'_>,
    servers: &Servers,
    trust: &mut Option<http::Trust<'static>>,
    depth: u32,
) -> Outcome {
    let id = dm().list[index].id.clone();
    let entry = match catalogue.find(&id, ARCH) {
        Ok(entry) => entry,
        Err(err) => {
            let comp = &mut dm().list[index];
            comp.state = "failed";
            comp.note = String::from(if err == comps::Error::NoComponent { "Нет в каталоге репозитория" } else { "Запись каталога испорчена" });
            comp.given_up = true;
            save_status(&dm().list);
            Line::to_log().str("sysupdate: компоненты: ").str(&id).str(": ").str(err.text()).end();
            return Outcome::GiveUp;
        }
    };
    {
        let comp = &mut dm().list[index];
        comp.title = entry.name().to_string();
        comp.package = entry.package.to_string();
        comp.version = entry.version.to_string();
        comp.total = entry.size;
    }
    let updating = dm().update && installed_package(entry.package).is_some_and(|(have, manifest)| osupdate::replaces(entry.version, entry.manifest.as_ref(), &have, Some(&manifest)));
    if package_installed(entry.package) && !updating {
        // 21.12: a non-free one is installed when its closed part is here too.
        if !fetched(entry.package) {
            return fetch_closed(index, entry.package, trust, false);
        }
        let comp = &mut dm().list[index];
        comp.state = "installed";
        comp.note = String::new();
        save_status(&dm().list);
        return Outcome::Installed;
    }
    if updating && waits_for_close(&entry) {
        Line::new().str("sysupdate: ").str(entry.package).str(" ").str(entry.version).str(" уже скачан и ждёт, пока закроют программу").end();
        return Outcome::Deferred;
    }
    // Компоненты, которые ставятся раньше (DDK на ldhost и т. п.).
    let mut later = false;
    if depth < 3 {
        let needs: Vec<String> = entry.needs().map(ToString::to_string).collect();
        for need in needs {
            let at = match dm().list.iter().position(|comp| comp.id == need) {
                Some(at) => at,
                None => {
                    dm().list.push(new_comp(&need));
                    dm().list.len() - 1
                }
            };
            if dm().list[at].state == "installed" {
                continue;
            }
            match process(at, catalogue, servers, trust, depth + 1) {
                Outcome::Installed => {}
                // Новая программа не встаёт на старый нужный ей пакет.
                Outcome::Deferred => later = true,
                other => {
                    let comp = &mut dm().list[index];
                    comp.state = if matches!(other, Outcome::Retry) { "retry" } else { "failed" };
                    comp.note = format!("Сначала нужен компонент {need}");
                    save_status(&dm().list);
                    return other;
                }
            }
        }
    }

    // 23.12: the same or a newer one on the medium (the open part of Broadcom
    // wl is on every ISO, a package on a stick) - nothing to download.
    if !updating {
        if let Some(outcome) = install_from_medium(index, Some(entry.version), trust, false) {
            return outcome;
        }
    }
    let title = dm().list[index].title.clone();
    let _ = user_progs::mkdir(CACHE_DIR, 0o755);
    let _ = user_progs::mkdir(COMP_DIR, 0o755);
    dm().current = index;
    dm().shown = u64::MAX;
    dm().quarter = 0;
    dm().list[index].state = "downloading";
    dm().list[index].note = String::new();
    save_status(&dm().list);
    notify_begin(&format!("Скачивается {title}"), &format!("{} МБ из интернета. Можно работать — это идёт фоном.", mib(entry.size)));
    // 23.12: сначала постоянный выпуск программ (`tools`), потом, как раньше,
    // рядом с индексом. Недокачанное с первого продолжает второй: файл тот же
    // (хеш из подписанного каталога).
    let mut got = Err(Failure::Mirrors(""));
    if dm().tools {
        let tools = servers.tools();
        let mirrors: Vec<usize> = (0..tools.len).collect();
        got = download(&tools, &mirrors, entry.file, entry.size, &entry.sha256, &COMP_TARGET, trust, Tell::Component);
        if matches!(got, Err(Failure::Mirrors(_))) {
            println("sysupdate: компоненты: в tools файла нет или он не скачался - ищу рядом с индексом");
        }
    }
    if matches!(got, Err(Failure::Mirrors(_))) {
        let mirrors: Vec<usize> = (0..servers.len).collect();
        got = download(servers, &mirrors, entry.file, entry.size, &entry.sha256, &COMP_TARGET, trust, Tell::Component);
    }
    match got {
        Ok(()) => {}
        Err(Failure::Mirrors(why) | Failure::Fatal(why)) => {
            let comp = &mut dm().list[index];
            comp.state = "retry";
            comp.note = why.to_string();
            save_status(&dm().list);
            notify(&format!("{title} не скачался"), &format!("{why}. Повторю позже сам."), OPEN_LIST);
            return Outcome::Retry;
        }
    }
    Line::new().str("sysupdate: скачано и проверено: ").str(entry.file).end();

    if entry.packed() {
        Line::new().str("sysupdate: компоненты: разжимаю ").str(entry.file).str(" (").num(mib(entry.unpacked)).str(" МБ)").end();
        if let Err(why) = unpack(COMP_TARGET.file, COMP_PACKAGE, entry.unpacked, index) {
            let _ = user_progs::remove(COMP_TARGET.file);
            let comp = &mut dm().list[index];
            comp.state = "retry";
            comp.note = why.to_string();
            save_status(&dm().list);
            Line::to_log().str("sysupdate: компоненты: ").str(&id).str(": ").str(why).end();
            return Outcome::Retry;
        }
        let _ = user_progs::remove(COMP_TARGET.file);
    } else {
        let _ = user_progs::remove(COMP_PACKAGE);
        if user_progs::rename(COMP_TARGET.file, COMP_PACKAGE) < 0 {
            dm().list[index].state = "retry";
            dm().list[index].note = String::from("Не удалось переложить пакет (/var)");
            save_status(&dm().list);
            return Outcome::Retry;
        }
    }

    // Пакеты с носителя (корень Debian) ставит задача ядра `firstpkgs`.
    let mut said = false;
    while first_packages_running() {
        if !said {
            said = true;
            dm().list[index].state = "waiting";
            dm().list[index].note = String::from("Ждёт установки программ с носителя");
            save_status(&dm().list);
            println("sysupdate: компоненты: жду, пока поставятся программы с носителя");
        }
        sleep_ms(3_000);
    }

    dm().list[index].state = "installing";
    dm().list[index].note = String::new();
    save_status(&dm().list);
    if let Err(why) = install_requirements(COMP_PACKAGE) {
        let comp = &mut dm().list[index];
        comp.state = "failed";
        comp.note = why.clone();
        comp.given_up = true;
        save_status(&dm().list);
        notify(&format!("{title} не установлен"), &why, OPEN_LIST);
        return Outcome::GiveUp;
    }
    Line::new().str("sysupdate: компоненты: pkg install ").str(&id).end();
    let how = if later && updating { "--later " } else if updating { "--auto " } else { "" };
    let code = user_progs::wait(user_progs::spawn(&format!("/bin/pkg install {how}{COMP_PACKAGE}")));
    let _ = user_progs::remove(COMP_PACKAGE);
    if code == PKG_DEFERRED {
        let comp = &mut dm().list[index];
        comp.state = "installed";
        comp.done = comp.total;
        comp.note = String::from("Обновится, когда программу закроют");
        if let Some((have, _)) = installed_package(entry.package) {
            comp.version = have;
        }
        save_status(&dm().list);
        Line::new().str("sysupdate: ").str(&id).str(" ").str(entry.version).str(" скачан и ждёт, пока закроют программу").end();
        return Outcome::Deferred;
    }
    if code != 0 || !package_installed(entry.package) {
        let comp = &mut dm().list[index];
        comp.state = "failed";
        comp.note = format!("pkg install: код {code}");
        comp.given_up = true;
        save_status(&dm().list);
        notify(&format!("{title} не установлен"), "Система отказалась его ставить; подробности - в журнале. Попробуйте ещё раз: кнопка «Повторить» в списке.", OPEN_LIST);
        return Outcome::GiveUp;
    }
    // 21.12: the closed part of a non-free component, from its maker.
    if !fetched(entry.package) {
        match fetch_closed(index, entry.package, trust, false) {
            Outcome::Installed => {}
            other => return other,
        }
    }
    wake_drvd(entry.package);
    let comp = &mut dm().list[index];
    comp.state = "installed";
    comp.done = comp.total;
    comp.note = String::new();
    save_status(&dm().list);
    Line::new().str("sysupdate: компонент установлен: ").str(&id).str(" ").str(entry.version).end();
    if updating {
        notify(&format!("{title} обновлён"), &format!("Теперь версия {}.", entry.version), None);
    } else if entry.driver() {
        notify(&format!("{title} установлен"), "Драйвер запустится сам; состояние — в Диспетчере устройств.", None);
    } else {
        notify_installed(entry.package, &format!("{title} установлен"), "Можно пользоваться.");
    }
    Outcome::Installed
}

/// Поставить компонент `index` пакетом с носителя (23.12): `/media`, ISO,
/// флешка. `least` - версия каталога: старее неё носитель не годится. `None` -
/// на носителе ничего подходящего (и ничего не сделано).
fn install_from_medium(index: usize, least: Option<&str>, trust: &mut Option<http::Trust<'static>>, local: bool) -> Option<Outcome> {
    let name = dm().list[index].package.clone();
    if !package_installed(&name) {
        let mut buffer = alloc::vec![0u8; fpk::MAX_MANIFEST];
        let found = user_progs::medium::find(&name, &mut buffer).filter(|found| found.name == name)?;
        drop(buffer);
        if least.is_some_and(|least| osupdate::newer(least, &found.version)) {
            return None;
        }
        Line::new().str("sysupdate: компоненты: ").str(&name).str(" ").str(&found.version).str(" есть на носителе: ").str(&found.path).end();
        dm().list[index].state = "installing";
        dm().list[index].note = String::new();
        save_status(&dm().list);
        if !pkg_install(&found.path) {
            Line::to_log().str("sysupdate: компоненты: ").str(&name).str(" с носителя не встал").end();
            return None;
        }
        dm().list[index].version = found.version;
    }
    if !fetched(&name) {
        match fetch_closed(index, &name, trust, local) {
            Outcome::Installed => {}
            other => return Some(other),
        }
    }
    wake_drvd(&name);
    let comp = &mut dm().list[index];
    comp.state = "installed";
    comp.done = comp.total;
    comp.note = String::new();
    let (id, version, title) = (comp.id.clone(), comp.version.clone(), comp.title.clone());
    save_status(&dm().list);
    Line::new().str("sysupdate: компонент установлен: ").str(&id).str(" ").str(&version).end();
    notify_installed(&name, &format!("{title}: установлено"), "Поставлено с носителя, ничего скачивать не пришлось.");
    Some(Outcome::Installed)
}

fn new_comp(id: &str) -> Comp {
    Comp {
        id: id.to_string(),
        state: "queued",
        done: 0,
        total: 0,
        title: id.to_string(),
        package: id.to_string(),
        version: String::new(),
        note: String::new(),
        given_up: false,
    }
}

/// Сложить список заново по `want=`: новые — в очередь, известные — со своим
/// состоянием, снятые — из списка.
fn refresh() {
    let wanted = wanted_ids();
    let old = core::mem::take(&mut dm().list);
    let previous = load_status();
    for id in wanted {
        if let Some(comp) = old.iter().position(|comp| comp.id == id) {
            let mut comp = old_comp(&old[comp]);
            if comp.state == "installed" && !(package_installed(&comp.package) && fetched(&comp.package)) {
                // Удалили (pkg remove) - снова в очередь.
                comp.state = "queued";
            }
            dm().list.push(comp);
            continue;
        }
        let mut comp = new_comp(&id);
        if let Some((_, package, version, title)) = previous.iter().find(|(have, ..)| *have == id) {
            if !package.is_empty() {
                comp.package = package.clone();
            }
            comp.version = version.clone();
            if !title.is_empty() {
                comp.title = title.clone();
            }
        }
        if package_installed(&comp.package) && fetched(&comp.package) {
            comp.state = "installed";
        }
        dm().list.push(comp);
    }
}

fn old_comp(comp: &Comp) -> Comp {
    Comp {
        id: comp.id.clone(),
        state: comp.state,
        done: comp.done,
        total: comp.total,
        title: comp.title.clone(),
        package: comp.package.clone(),
        version: comp.version.clone(),
        note: comp.note.clone(),
        given_up: comp.given_up,
    }
}

/// Подписанный каталог компонентов с первого репозитория, который его отдал.
fn fetch_components(servers: &Servers, trusted: &Trusted, trust: &mut Option<http::Trust<'static>>) -> Option<String> {
    // 23.12: сначала каталог постоянного выпуска программ (`tools`): его
    // обновляют, не выпуская системы. Нет там каталога - рядом с индексом.
    let tools = servers.tools();
    for server in &tools.list[..tools.len] {
        let Some(text) = signed_text(server, &COMPONENT_FILES, trusted, trust) else { continue };
        if comps::Catalogue::parse(text).is_ok() {
            Line::new().str("sysupdate: компоненты: каталог из ").str(server.base.as_str()).end();
            let _ = write_text(COMP_CATALOGUE, text);
            dm().tools = true;
            return Some(text.to_string());
        }
    }
    dm().tools = false;
    println("sysupdate: компоненты: в tools каталога нет - беру рядом с индексом");
    let mut probes: [Option<Probe>; MAX_SERVERS] = [const { None }; MAX_SERVERS];
    for index in 0..servers.len {
        let started = probe_start();
        let Some(text) = signed_text(&servers.list[index], &COMPONENT_FILES, trusted, trust) else {
            probes[index] = Some(Probe::failed(started));
            continue;
        };
        if let Err(err) = comps::Catalogue::parse(text) {
            Line::to_log().str("sysupdate: ").str(err.text()).end();
            probes[index] = Some(Probe::refused(started, "каталог компонентов не разбирается"));
            continue;
        }
        probes[index] = Some(Probe::answered(started, ""));
        save_probes(servers, &probes, None);
        let _ = write_text(COMP_CATALOGUE, text);
        return Some(text.to_string());
    }
    save_probes(servers, &probes, None);
    None
}

/// Пауза перед новым кругом после отказа: 1, 2, 4… 30 минут; сеть пропала и
/// появилась — круг сразу.
fn pause(minutes: u64) {
    let mut left = minutes * 60;
    let had_net = net_up();
    while left > 0 {
        sleep_ms(3_000);
        left = left.saturating_sub(3);
        if !had_net && net_up() {
            return;
        }
    }
}

/// `components [--once]`: скачать и поставить всё из `/etc/components.cfg`.
///
/// Код возврата: 0 — всё стоит (или ставить нечего), 1 — с `--once`: не всё
/// получилось, 2 — что-то не ставится вовсе (нет в каталоге, отказ `pkg`).
fn components(argument: Option<&str>) -> i64 {
    if uid() != 0 {
        println("sysupdate: ставить компоненты может только root");
        return 1;
    }
    // Разжатие держит индекс контейнера и кусок по 256 КиБ, манифест пакета
    // бывает в мегабайт; 21.12: закрытая часть несвободного компонента -
    // архив (Broadcom: 2,9 МБ) и весь tar в памяти (7,4 МБ, рост вектора).
    let _ = user_progs::heap_size(48 * 1024 * 1024);
    let once = argument == Some("--once");
    let _ = user_progs::mkdir(CACHE_DIR, 0o755);
    let _ = user_progs::mkdir(COMP_DIR, 0o755);
    let _ = user_progs::mkdir("/var/lib", 0o755);
    let _ = user_progs::mkdir(COMP_STATE_DIR, 0o755);
    // SAFETY: программа однопоточная, служба одна.
    unsafe {
        *core::ptr::addr_of_mut!(DAEMON) = Some(Daemon { update: false, tools: false, list: Vec::new(), current: 0, shown: u64::MAX, quarter: 0, card: None });
    }
    let mut delay = 1u64;
    let mut said_offline = false;
    // На загрузке адрес DHCP приходит через секунды: «нет сети» говорится
    // человеку, только если её нет дольше 20 с.
    let mut offline_since: Option<u64> = None;
    let mut installed_now = 0u32;
    let mut medium = String::new();
    loop {
        refresh();
        save_status(&dm().list);
        let pending: Vec<usize> = (0..dm().list.len()).filter(|&i| dm().list[i].state != "installed" && !dm().list[i].given_up).collect();
        if pending.is_empty() {
            let failed = dm().list.iter().filter(|comp| comp.given_up).count();
            Line::new()
                .str("sysupdate: компоненты: готово (установлено сейчас: ")
                .num(u64::from(installed_now))
                .str(", не ставится: ")
                .num(failed as u64)
                .str(")")
                .end();
            return if failed > 0 { 2 } else { 0 };
        }
        if !net_up() {
            // 23.12: без сети - то, что есть на носителе: пакет с флешки или
            // ISO, закрытая часть Broadcom, скачанная на другом компьютере.
            // Флешки перечитываются, только когда список их пакетов другой;
            // сам файл производителя ищется по имени и размеру (`stat`).
            let now = user_progs::medium::signature();
            let changed = now != medium;
            medium = now;
            let mut local = 0;
            for &i in &pending {
                let half = package_installed(&dm().list[i].package);
                if !changed && !half {
                    continue;
                }
                if matches!(install_from_medium(i, None, &mut None, true), Some(Outcome::Installed)) {
                    local += 1;
                }
            }
            if local > 0 {
                installed_now += local;
                continue;
            }
            for &i in &pending {
                // Причина закрытой части (что скачать и куда положить) уже там.
                if dm().list[i].state == "network" && !dm().list[i].note.is_empty() {
                    continue;
                }
                dm().list[i].state = "network";
                dm().list[i].note = String::from("Ждёт подключения к сети");
            }
            save_status(&dm().list);
            let since = *offline_since.get_or_insert_with(user_progs::uptime_ms);
            if !said_offline && user_progs::uptime_ms().saturating_sub(since) >= 20_000 {
                said_offline = true;
                let names: Vec<&str> = pending.iter().map(|&i| dm().list[i].title.as_str()).collect();
                notify("Нет сети", &format!("{} скачается, когда появится подключение к интернету.", names.join(", ")), None);
                println("sysupdate: компоненты: нет сети — жду подключения");
            }
            if once {
                return 1;
            }
            sleep_ms(3_000);
            continue;
        }
        offline_since = None;
        if said_offline {
            said_offline = false;
            println("sysupdate: компоненты: сеть появилась");
        }

        let Some((servers, mut trust)) = prepare(None) else { return 1 };
        let Some(trusted) = trusted_keys() else { return 1 };
        let Some(text) = fetch_components(&servers, &trusted, &mut trust) else {
            for &i in &pending {
                dm().list[i].state = "retry";
                dm().list[i].note = String::from("Сервер компонентов не ответил");
            }
            save_status(&dm().list);
            println("sysupdate: компоненты: ни один репозиторий не отдал каталог компонентов");
            if once {
                return 1;
            }
            Line::new().str("sysupdate: компоненты: повтор через ").num(delay).str(" мин").end();
            pause(delay);
            delay = (delay * 2).min(30);
            continue;
        };
        let Ok(catalogue) = comps::Catalogue::parse(&text) else { return 1 };
        let mut retry = false;
        for i in pending {
            if dm().list[i].state == "installed" {
                continue;
            }
            match process(i, &catalogue, &servers, &mut trust, 0) {
                Outcome::Installed => installed_now += 1,
                Outcome::Retry => retry = true,
                Outcome::GiveUp | Outcome::Deferred => {}
            }
        }
        if retry {
            if once {
                return 1;
            }
            Line::new().str("sysupdate: компоненты: повтор через ").num(delay).str(" мин").end();
            pause(delay);
            delay = (delay * 2).min(30);
        } else {
            delay = 1;
        }
    }
}

// ---------------------------------------------------------------------------
// Несвободные компоненты: закрытая часть от производителя (21.12)
// ---------------------------------------------------------------------------
//
// Пакет компонента `broadcom-wl` - наша открытая обвязка (драйвер-хост с
// открытой частью Broadcom wl). Закрытую часть, `lib/wlc_hybrid.o_shipped`,
// FossAi не распространяет: лицензия Broadcom разрешает раздавать её только
// целиком, неизменённой и с обязательством возместить Broadcom убытки, а
// скомпоновать её с хостом под GPL-2.0 и раздать готовое нельзя. Поэтому её
// скачивает эта машина - с сайта Broadcom, по `/opt/<пакет>/fetch.cfg`:
//
//   licence=Broadcom ...   имя лицензии для человека
//   url=...                архив (несколько - зеркала одного файла, имя одно)
//   size=, sha256=         архива
//   member=, sha256=, to=  файл архива (.tar.gz), его хеш и куда положить
//
// и только если человек принял лицензию: `accept=<id>` в /etc/components.cfg
// пишет `ui components accept <id>` после окна UAC (кнопка «Установить
// Broadcom wl» Диспетчера устройств, `sysupdate components accept <id>`).
// `mirror=<адрес>/` там же - свой сервер с этим же файлом первым (стенд,
// машины без выхода к Broadcom); хеш тот же.

const FETCH_TARGET: Target = Target {
    file: "/var/cache/components/fetch.bin",
    part: "/var/cache/components/fetch.bin.part",
    want: "/var/cache/components/fetch.bin.want",
};

struct FetchMember {
    name: String,
    sha256: [u8; 32],
    to: String,
}

struct FetchPlan {
    licence: String,
    urls: Vec<String>,
    size: u64,
    sha256: [u8; 32],
    members: Vec<FetchMember>,
}

/// `/opt/<package>/fetch.cfg`; `None` - у пакета нет закрытой части.
fn fetch_plan(package: &str) -> Option<FetchPlan> {
    let text = read_text(&format!("/opt/{package}/fetch.cfg"), 16384)?;
    let mut plan = FetchPlan { licence: String::new(), urls: Vec::new(), size: 0, sha256: [0; 32], members: Vec::new() };
    for line in text.lines().map(str::trim).filter(|line| !line.starts_with('#')) {
        let Some((key, value)) = line.split_once('=') else { continue };
        let value = value.trim();
        match key.trim() {
            "licence" => plan.licence = value.to_string(),
            "url" if value.starts_with("https://") || value.starts_with("http://") => plan.urls.push(value.to_string()),
            "size" => plan.size = value.parse().unwrap_or(0),
            "sha256" => {
                let hash = osupdate::from_hex::<32>(value).unwrap_or([0; 32]);
                match plan.members.last_mut() {
                    Some(member) if member.to.is_empty() => member.sha256 = hash,
                    _ => plan.sha256 = hash,
                }
            }
            "member" => plan.members.push(FetchMember { name: value.to_string(), sha256: [0; 32], to: String::new() }),
            "to" if value.starts_with("/var/lib/") && !value.contains("..") => {
                if let Some(member) = plan.members.last_mut() {
                    member.to = value.to_string();
                }
            }
            _ => {}
        }
    }
    Some(plan)
}

/// Всё ли закрытое на месте (пакета без `fetch.cfg` это не касается).
fn fetched(package: &str) -> bool {
    let Some(plan) = fetch_plan(package) else { return true };
    let mut info = user_abi::Stat::default();
    plan.members.iter().all(|member| !member.to.is_empty() && user_progs::stat(&member.to, &mut info) == 0)
}

/// Значения ключа `key=` в `/etc/components.cfg`.
fn config_words(key: &str) -> Vec<String> {
    let text = read_text(COMP_CONFIG, 8192).unwrap_or_default();
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(list) = line.trim().strip_prefix(key).and_then(|rest| rest.strip_prefix('=')) {
            out.extend(list.split([' ', ',']).filter(|word| !word.is_empty()).map(ToString::to_string));
        }
    }
    out
}

fn fetch_failed(index: usize, why: String, give_up: bool) -> Outcome {
    let comp = &mut dm().list[index];
    comp.state = if give_up { "failed" } else { "retry" };
    comp.note = why;
    comp.given_up = give_up;
    save_status(&dm().list);
    Line::to_log().str("sysupdate: компоненты: ").str(&dm().list[index].id).str(": ").str(&dm().list[index].note).end();
    if give_up { Outcome::GiveUp } else { Outcome::Retry }
}

/// Скачать и разложить закрытую часть компонента `index` (пакет `package`).
///
/// `local` (23.12) - сети нет: только файл производителя с флешки
/// ([`closed_on_medium`]).
fn fetch_closed(index: usize, package: &str, trust: &mut Option<http::Trust<'static>>, local: bool) -> Outcome {
    let id = dm().list[index].id.clone();
    let Some(plan) = fetch_plan(package) else { return Outcome::Installed };
    if !config_words("accept").iter().any(|have| *have == id) {
        return fetch_failed(
            index,
            format!(
                "Нужно согласие с лицензией ({}): Диспетчер устройств › карта › «Установить драйвер Broadcom»",
                plan.licence
            ),
            true,
        );
    }
    let Some(file) = plan.urls.first().and_then(|url| url.rsplit_once('/')).map(|(_, name)| name.to_string()) else {
        return fetch_failed(index, String::from("В fetch.cfg нет адреса"), true);
    };
    if plan.size == 0 || plan.members.is_empty() || plan.urls.iter().any(|url| !url.ends_with(&format!("/{file}"))) {
        return fetch_failed(index, String::from("fetch.cfg испорчен"), true);
    }
    // 23.12: the maker's file brought on a stick - the same hash.
    if let Some(from) = closed_on_medium(&file, plan.size) {
        let archive = read_bytes(&from, plan.size as usize + 1).filter(|bytes| {
            let mut hasher = fpk::Hasher::new();
            hasher.update(bytes);
            hasher.finish() == plan.sha256
        });
        if let Some(archive) = archive {
            Line::new().str("sysupdate: компоненты: закрытая часть ").str(&id).str(" с носителя: ").str(&from).end();
            return place_closed(index, &file, &archive, &plan);
        }
        Line::to_log().str("sysupdate: ").str(&from).str(" не сходится с SHA-256 производителя").end();
    }
    if local {
        let comp = &mut dm().list[index];
        comp.state = "network";
        comp.note = format!("Нужен файл производителя: подключите сеть или скачайте на другом компьютере {} и положите на флешку", plan.urls[0]);
        save_status(&dm().list);
        return Outcome::Retry;
    }
    // Свой сервер (mirror=) первым, потом адреса производителя.
    let mut servers = Servers { list: [const { Server { base: Text::new() } }; MAX_SERVERS], len: 0 };
    let bases = config_words("mirror").into_iter().chain(plan.urls.iter().map(|url| url[..url.len() - file.len()].to_string()));
    for base in bases {
        if servers.len == MAX_SERVERS || !(base.starts_with("http://") || base.starts_with("https://")) {
            continue;
        }
        let entry = &mut servers.list[servers.len];
        entry.base = Text::new();
        if entry.base.push(&base) && (base.ends_with('/') || entry.base.push("/")) {
            servers.len += 1;
        }
    }
    dm().list[index].state = "downloading";
    dm().list[index].note = format!("Закрытая часть: {file} с сайта производителя");
    dm().list[index].total = plan.size;
    dm().list[index].done = 0;
    dm().current = index;
    dm().shown = u64::MAX;
    save_status(&dm().list);
    Line::new().str("sysupdate: компоненты: закрытая часть ").str(&id).str(": ").str(&file).str(" (лицензия: ").str(&plan.licence).str(")").end();
    let mirrors: Vec<usize> = (0..servers.len).collect();
    if let Err(Failure::Mirrors(why) | Failure::Fatal(why)) =
        download(&servers, &mirrors, &file, plan.size, &plan.sha256, &FETCH_TARGET, trust, Tell::Component)
    {
        return fetch_failed(index, format!("Закрытая часть не скачалась: {why}"), false);
    }
    Line::new().str("sysupdate: скачано и проверено: ").str(&file).end();
    let archive = read_bytes(FETCH_TARGET.file, plan.size as usize + 1);
    let _ = user_progs::remove(FETCH_TARGET.file);
    match archive {
        Some(archive) => place_closed(index, &file, &archive, &plan),
        None => fetch_failed(index, format!("{file}: не читается"), false),
    }
}

/// The maker's archive on a stick or in `/media` (23.12), by name and size.
fn closed_on_medium(file: &str, size: u64) -> Option<String> {
    let mut info = user_abi::Stat::default();
    user_progs::medium::PLACES
        .iter()
        .map(|place| format!("{place}/{file}"))
        .find(|path| user_progs::stat(path, &mut info) == 0 && info.size == size)
}

/// Разложить архив производителя (хеш уже сверен) по `fetch.cfg`.
fn place_closed(index: usize, file: &str, archive: &[u8], plan: &FetchPlan) -> Outcome {
    let Some(tar) = gunzip(archive) else {
        return fetch_failed(index, format!("{file}: не gzip"), false);
    };
    for member in &plan.members {
        let Some(data) = tar_member(&tar, &member.name) else {
            return fetch_failed(index, format!("{file}: нет {}", member.name), true);
        };
        let mut hasher = fpk::Hasher::new();
        hasher.update(data);
        if hasher.finish() != member.sha256 {
            return fetch_failed(index, format!("{}: не сходится с SHA-256", member.name), true);
        }
        if let Some((dir, _)) = member.to.rsplit_once('/') {
            let _ = user_progs::mkdir(dir, 0o755);
        }
        if !write_bytes(&member.to, data) {
            return fetch_failed(index, format!("Не удалось записать {}", member.to), false);
        }
        Line::new().str("sysupdate: компоненты: ").str(&member.to).str(" на месте (").num(data.len() as u64).str(" байт, SHA-256 сходится)").end();
    }
    Outcome::Installed
}

fn read_bytes(path: &str, limit: usize) -> Option<Vec<u8>> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut chunk = alloc::vec![0u8; 64 * 1024];
    loop {
        let got = read(fd, &mut chunk);
        if got <= 0 || out.len() > limit {
            break;
        }
        out.extend_from_slice(&chunk[..got as usize]);
    }
    close(fd);
    (out.len() <= limit).then_some(out)
}

fn write_bytes(path: &str, data: &[u8]) -> bool {
    let part = format!("{path}.part");
    let fd = user_progs::open_write(&part, true, true);
    if fd < 0 {
        return false;
    }
    let mut at = 0;
    while at < data.len() {
        let wrote = user_progs::write(fd, &data[at..(at + 64 * 1024).min(data.len())]);
        if wrote <= 0 {
            close(fd);
            return false;
        }
        at += wrote as usize;
    }
    close(fd);
    user_progs::rename(&part, path) >= 0
}

/// Содержимое `.gz` (RFC 1952: заголовок, deflate, хвост не проверяется -
/// хеш архива проверен целиком, хеш файла - отдельно).
fn gunzip(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return None;
    }
    let flags = data[3];
    let mut at = 10usize;
    if flags & 4 != 0 {
        let extra = usize::from(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
        at += 2 + extra;
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            at += data.get(at..)?.iter().position(|&b| b == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    miniz_oxide::inflate::decompress_to_vec_with_limit(data.get(at..data.len() - 8)?, 64 << 20).ok()
}

/// Файл `name` архива tar (ustar: имя, приставка, размер восьмеричным).
fn tar_member<'a>(tar: &'a [u8], name: &str) -> Option<&'a [u8]> {
    let field = |block: &'a [u8]| -> &'a str {
        let end = block.iter().position(|&b| b == 0).unwrap_or(block.len());
        core::str::from_utf8(&block[..end]).unwrap_or("")
    };
    let mut at = 0usize;
    while at + 512 <= tar.len() {
        let header = &tar[at..at + 512];
        if header.iter().all(|&b| b == 0) {
            return None;
        }
        let size = usize::from_str_radix(field(&header[124..136]).trim(), 8).ok()?;
        let prefix = field(&header[345..500]);
        let short = field(&header[..100]);
        let full = if prefix.is_empty() { short.to_string() } else { format!("{prefix}/{short}") };
        let body = at + 512;
        if full.trim_start_matches("./") == name && matches!(header[156], b'0' | 0) {
            return tar.get(body..body + size);
        }
        at = body + size.div_ceil(512) * 512;
    }
    None
}

/// `components accept <id>`: принять лицензию несвободного компонента -
/// человек подтверждает окном UAC (ядро, `ui components accept`), служба
/// запускается сама.
fn components_accept(id: Option<&str>) -> i64 {
    let Some(id) = id.filter(|id| comps::valid_id(id)) else {
        usage();
        return 2;
    };
    println(&format!("sysupdate: компонент {id} несвободный: подтвердите согласие с лицензией в окне системы"));
    let mut out = alloc::vec![0u8; user_abi::KERNEL_COMMAND_OUT];
    let line = format!("ui components accept {id}");
    loop {
        let got = user_progs::kernel_command(&line, &mut out);
        if got == user_abi::ERR_AGAIN {
            sleep_ms(500);
            continue;
        }
        if got < 0 {
            println(&format!("sysupdate: согласие не дано ({got})"));
            return 1;
        }
        let text = String::from_utf8_lossy(&out[..got as usize]).to_string();
        println(text.trim_end());
        return if text.contains("FAILED") { 1 } else { 0 };
    }
}

// ── Итоги опроса серверов (21.12) ───────────────────────────────────────────
//
// Роман: «для чего в параметрах ссылки? сделай типа update-github — ok».
// После каждого опроса (`check`, `install`, каталоги драйверов и компонентов)
// программа пишет строку на сервер в `osupdate::servers::STATUS_FILE`:
// ответил ли он, за сколько, что предложил, откуда взято обновление.
// «Параметры» показывают по ней «GitHub — доступен», а не адреса. Сервер,
// которого этот опрос не спрашивал (каталог берётся у первого ответившего),
// сохраняет прежнюю строку.

/// Ответ одного сервера.
struct Probe {
    ok: bool,
    ms: u64,
    version: String,
    note: String,
}

/// Причина последнего отказа: её ставят `complain` и проверка подписи.
static mut NOTE: String = String::new();

fn set_note(text: &str) {
    // SAFETY: программа однопоточная; статик принадлежит этой задаче.
    let note = unsafe { &mut *core::ptr::addr_of_mut!(NOTE) };
    note.clear();
    note.push_str(text);
}

fn take_note() -> String {
    // SAFETY: см. `set_note`.
    let note = unsafe { &mut *core::ptr::addr_of_mut!(NOTE) };
    core::mem::take(note)
}

/// Начало опроса одного сервера: причина прежнего отказа забыта.
fn probe_start() -> u64 {
    set_note("");
    user_progs::uptime_ms()
}

impl Probe {
    fn answered(started: u64, version: &str) -> Self {
        Self { ok: true, ms: user_progs::uptime_ms().saturating_sub(started), version: version.to_string(), note: String::new() }
    }

    /// Не ответил или ответ не прошёл проверку: причина — из `NOTE`.
    fn failed(started: u64) -> Self {
        let mut note = take_note();
        if note.is_empty() {
            note = String::from("нет ответа");
        }
        Self { ok: false, ms: user_progs::uptime_ms().saturating_sub(started), version: String::new(), note }
    }

    /// Ответил, но не тем.
    fn refused(started: u64, why: &str) -> Self {
        Self { ok: false, ms: user_progs::uptime_ms().saturating_sub(started), version: String::new(), note: why.to_string() }
    }
}

/// Поле строки итогов (`key=value` через табуляцию).
fn status_field<'a>(line: &'a str, key: &str) -> &'a str {
    line.split('\t').find_map(|f| f.strip_prefix(key).and_then(|r| r.strip_prefix('='))).unwrap_or("")
}

/// Записать итоги опроса: строки опрошенных серверов — новые, прочих — как
/// были. `chosen` — чьё предложение выбрано (`check`/`install`); без него
/// отметка остаётся у прежнего.
fn save_probes(servers: &Servers, probes: &[Option<Probe>], chosen: Option<usize>) {
    use osupdate::servers::{STATUS_DIR, STATUS_FILE};
    let previous = read_text(STATUS_FILE, 8192).unwrap_or_default();
    let now = time_now();
    let clean = |text: &str| text.replace(['\t', '\n', '\r'], " ");
    let mut out = String::new();
    for index in 0..servers.len {
        let base = servers.list[index].base.as_str();
        let old = previous.lines().find(|line| status_field(line, "server") == base);
        match probes.get(index).and_then(Option::as_ref) {
            Some(probe) => {
                let mark = match chosen {
                    Some(best) => best == index,
                    None => old.is_some_and(|line| status_field(line, "chosen") == "1"),
                };
                out.push_str(&format!(
                    "server={base}\tstate={}\tms={}\tat={now}\tversion={}\tchosen={}\tnote={}\n",
                    if probe.ok { "ok" } else { "fail" },
                    probe.ms,
                    clean(&probe.version),
                    u8::from(mark),
                    clean(&probe.note)
                ));
            }
            None => {
                if let Some(line) = old {
                    out.push_str(line);
                    out.push('\n');
                }
            }
        }
    }
    let _ = user_progs::mkdir("/var/lib", 0o755);
    let _ = user_progs::mkdir(STATUS_DIR, 0o755);
    if write_text(STATUS_FILE, &out) {
        Line::new().str("sysupdate: итоги опроса серверов записаны в ").str(STATUS_FILE).end();
    }
}

// ── Обновление стоящего вместе с системой (23.12) ───────────────────────────
//
// Образ обновления несёт только систему. Пакеты-драйверы (`ldhost-*`, прошивки
// Wi-Fi), OBSOS, Craft и загружаемые программы лежат на разделе состояния и
// оставались той версии, с которой машину поставили: Роман обновился до
// 0.9.1384 и увидел прежний браузер. Теперь:
//
// * `install` после образа скачивает более новые драйверы в [`DRIVERS_NEXT`];
//   ставит их `drvd` новой системы на первой загрузке, без сети;
// * `refresh` - раз на версию системы и раз в сутки, его запускает ядро (`ui::netcomp`):
//   то же для драйверов, если машину обновила прежняя версия, и новые версии
//   стоящих программ каталога `components`. Чего на машине нет - не ставится.
//   Репозиторий предлагает систему новее - сначала она: его пакеты собраны
//   для неё.

const REFRESHED: &str = "/var/lib/components/refreshed";
/// О какой новой версии системы человеку уже сказано.
const TOLD: &str = "/var/lib/osupdate/told";
/// Сколько ждать сети (служба не висит в простое: без сети - до следующей
/// загрузки).
const REFRESH_NET_WAIT_S: u64 = 600;

/// Скачать пакеты-драйверы новее тех, что есть у машины, и отдать каждый
/// готовый файл в `keep(пакет, версия)`. `false` - что-то не скачалось.
fn newer_drivers(servers: &Servers, trusted: &Trusted, trust: &mut Option<http::Trust<'static>>, keep: &mut dyn FnMut(&str, &str) -> bool) -> bool {
    let mut buffer = alloc::vec![0u8; fpk::MAX_MANIFEST];
    let on_medium = user_progs::medium::packages(&mut buffer, |_, manifest| {
        manifest.field("drives").is_some() || manifest.name().is_ok_and(|name| name.ends_with("-firmware"))
    });
    drop(buffer);
    for index in 0..servers.len {
        let Some(text) = signed_text(&servers.list[index], &CATALOGUE_FILES, trusted, trust) else { continue };
        let text = text.to_string();
        let Ok(catalogue) = Catalogue::parse(&text) else { continue };
        let mut good = true;
        let mut count = 0u64;
        for entry in catalogue.entries(ARCH) {
            // Сверяется носитель, а не только стоящее: из `/media` драйвер
            // ставится карте, которая появится потом. Нет на носителе -
            // стоящее; нет нигде - найдёт `drvd`, если появится карта.
            let medium = on_medium.iter().find(|have| have.name == entry.package).map(|have| (have.version.clone(), have.manifest));
            let Some((have, manifest)) = medium.or_else(|| installed_package(entry.package)) else { continue };
            if !osupdate::replaces(entry.version, entry.manifest.as_ref(), &have, Some(&manifest)) {
                continue;
            }
            Line::new().str("sysupdate: драйвер ").str(entry.package).str(": есть ").str(&have).str(", в каталоге ").str(entry.version).end();
            if download(servers, &[index], entry.file, entry.size, &entry.sha256, &DRIVER_TARGET, trust, Tell::Quiet).is_err() || !keep(entry.package, entry.version) {
                good = false;
                continue;
            }
            count += 1;
        }
        Line::new().str("sysupdate: драйверы: новее стоящих - ").num(count).str(if good { "" } else { ", не всё скачалось" }).end();
        return good;
    }
    false
}

/// До установки обновления: драйверы версии `version` - в [`DRIVERS_NEXT`].
/// Отказ обновлению не мешает: `refresh` повторит после перезагрузки.
fn prefetch_drivers(path: Option<&str>, version: &str) {
    let Some((servers, mut trust)) = prepare(path) else { return };
    let Some(trusted) = trusted_keys() else { return };
    let _ = user_progs::mkdir(CACHE_DIR, 0o755);
    let _ = user_progs::mkdir(CACHE_DRIVERS, 0o755);
    let _ = user_progs::mkdir(DRIVERS_NEXT, 0o755);
    let _ = write_text(&format!("{DRIVERS_NEXT}/version"), &format!("{version}\n"));
    newer_drivers(&servers, &trusted, &mut trust, &mut |package, version| {
        let to = format!("{DRIVERS_NEXT}/{package}-{version}.fpk");
        let _ = user_progs::remove(&to);
        user_progs::rename(DRIVER_FILE, &to) >= 0
    });
}

/// `refresh`: 0 - всё стоящее не старее каталогов, 1 - не вышло (сеть,
/// сервер), 3 - репозиторий предлагает систему новее, сначала она.
fn refresh_installed() -> i64 {
    if uid() != 0 {
        println("sysupdate: обновлять драйверы и программы может только root");
        return 1;
    }
    let _ = user_progs::heap_size(48 * 1024 * 1024);
    for dir in [CACHE_DIR, CACHE_DRIVERS, COMP_DIR, "/var/lib", COMP_STATE_DIR] {
        let _ = user_progs::mkdir(dir, 0o755);
    }
    let Some(system) = installed_version() else { return 1 };
    let mut waited = 0;
    while !net_up() {
        if waited >= REFRESH_NET_WAIT_S {
            println("sysupdate: refresh: сети нет - до следующей загрузки");
            return 1;
        }
        sleep_ms(3_000);
        waited += 3;
    }
    let Some((servers, mut trust)) = prepare(None) else { return 1 };
    let Some(trusted) = trusted_keys() else { return 1 };
    let Some(offers) = offers(&servers, &mut trust) else { return 1 };
    if osupdate::newer(offers.best().version(), system.as_str()) {
        let version = offers.best().version();
        Line::new().str("sysupdate: refresh: сначала обновление системы до ").str(version).end();
        // Раз на версию: система ставится только по слову человека.
        if read_text(TOLD, 64).is_none_or(|told| told.trim() != version) {
            let _ = user_progs::notify_with(
                None,
                false,
                "Обновление системы",
                &format!("Доступно обновление: FossAi {version}"),
                "Новые версии программ придут после него.",
                Some(("Открыть обновление", "settings:update")),
            );
            let _ = user_progs::mkdir("/var/lib/osupdate", 0o755);
            let _ = write_text(TOLD, &format!("{version}\n"));
        }
        return 3;
    }

    // Драйверы - в /media: оттуда их берёт `drvd` (просьба `medium`).
    let mut drivers_came = false;
    let mut good = newer_drivers(&servers, &trusted, &mut trust, &mut |package, version| {
        let mut buffer = alloc::vec![0u8; fpk::MAX_MANIFEST];
        let done = user_progs::medium::put(DRIVER_FILE, package, version, &mut buffer);
        let _ = user_progs::remove(DRIVER_FILE);
        drivers_came |= done;
        done
    });
    if drivers_came {
        let _ = write_text("/var/lib/drvd/ask/medium", "");
    }

    // Программы: каталог components, только стоящие и только новее.
    // SAFETY: программа однопоточная, служба одна.
    unsafe {
        *core::ptr::addr_of_mut!(DAEMON) = Some(Daemon { update: true, tools: false, list: Vec::new(), current: 0, shown: u64::MAX, quarter: 0, card: None });
    }
    refresh();
    match fetch_components(&servers, &trusted, &mut trust) {
        Some(text) => {
            let Ok(catalogue) = comps::Catalogue::parse(&text) else { return 1 };
            // Удалённое человеком не возвращается: сверяется только стоящее.
            let old: Vec<comps::Component<'_>> = catalogue
                .entries(ARCH)
                .filter(|entry| {
                    installed_package(entry.package)
                        .is_some_and(|(have, manifest)| osupdate::replaces(entry.version, entry.manifest.as_ref(), &have, Some(&manifest)))
                })
                .filter(|entry| {
                    let waits = waits_for_close(entry);
                    if waits {
                        Line::new().str("sysupdate: программа ").str(entry.name()).str(" ").str(entry.version).str(": уже скачана, ждёт, пока её закроют").end();
                    }
                    !waits
                })
                .collect();
            let mut card = None;
            if !old.is_empty() {
                let names: Vec<&str> = old.iter().map(comps::Component::name).collect();
                let size = old.iter().map(|entry| entry.size).sum();
                card = user_progs::notify_start(
                    "Обновление программ",
                    "Программы обновляются",
                    &format!("{}: {} МБ. Можно работать - это идёт фоном.", names.join(", "), mib(size)),
                );
            }
            let mut done: Vec<String> = Vec::new();
            let mut left: Vec<&str> = Vec::new();
            for entry in &old {
                let Some((have, manifest)) = installed_package(entry.package) else { continue };
                // Одна программа могла поставить другую новее (`needs`).
                if !osupdate::replaces(entry.version, entry.manifest.as_ref(), &have, Some(&manifest)) {
                    continue;
                }
                Line::new().str("sysupdate: программа ").str(entry.name()).str(": стоит ").str(&have).str(", в каталоге ").str(entry.version).end();
                let at = match dm().list.iter().position(|comp| comp.id == entry.id) {
                    Some(at) => at,
                    None => {
                        dm().list.push(new_comp(entry.id));
                        dm().list.len() - 1
                    }
                };
                match process(at, &catalogue, &servers, &mut trust, 0) {
                    Outcome::Installed => done.push(format!("{} {}", entry.name(), entry.version)),
                    // Скачано; остальное сделает `pkg settle` - на закрытии
                    // программы или на следующей загрузке.
                    Outcome::Deferred => {}
                    Outcome::Retry | Outcome::GiveUp => {
                        left.push(entry.name());
                        good = false;
                    }
                }
            }
            if !left.is_empty() {
                let _ = user_progs::notify_with(
                    card,
                    false,
                    "Обновление программ",
                    "Обновились не все программы",
                    &format!("Не вышло: {}. Прежние версии работают; повторю позже.", left.join(", ")),
                    OPEN_LIST,
                );
            } else if !done.is_empty() {
                let _ = user_progs::notify_update(card, false, "Обновление программ", "Программы обновлены", &format!("{}.", done.join(", ")));
            } else if let Some(card) = card {
                // Всё скачанное ждёт, пока закроют программы: об этом говорит `pkg`.
                user_progs::notify_close(card);
            }
        }
        None => good = false,
    }
    // Файл состояния - снова только то, что выбрал человек (`want=`).
    let wanted = wanted_ids();
    dm().list.retain(|comp| wanted.contains(&comp.id));
    save_status(&dm().list);
    if good {
        let _ = write_text(REFRESHED, &format!("{}\n", system.as_str()));
        println("sysupdate: refresh: драйверы и программы соответствуют системе");
        return 0;
    }
    println("sysupdate: refresh: обновилось не всё - повторю на следующей загрузке");
    1
}
