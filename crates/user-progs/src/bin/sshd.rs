//! `sshd` — сервер SSH. Транспорт (фаза 37), вход по ключу и сеанс (фаза 38).
//!
//! # Что он делает
//!
//! Принимает соединение, договаривается об алгоритмах, проводит обмен ключами
//! по Curve25519, подписывает его ключом хоста и переходит на шифрование. Затем
//! пускает в систему по открытому ключу — и открывает сеанс: канал, команда,
//! вывод, код завершения. Снаружи это выглядит как обычный SSH:
//!
//! ```text
//!   ssh -i ~/.ssh/id_ed25519 roman@адрес uptime
//!   ssh -i ~/.ssh/id_ed25519 roman@адрес           # и дальше построчно
//! ```
//!
//! # Вход только по ключу, и это навсегда
//!
//! Пароля не будет. В `/etc/passwd` этой системы лежит итерированный FNV-1a, а
//! не функция выведения ключа (см. `crates/installer/src/account.rs`, там это
//! сказано прямо). Пускать по такому отпечатку **по сети** значило бы выдать
//! его за защиту: перебор словаря по FNV стоит ровно столько же, сколько его
//! вычисление. Единственный метод — `publickey`, и отказ во всём остальном
//! жёсткий.
//!
//! # Кого он пускает
//!
//! Того, кто есть в `/etc/passwd` и чей ключ записан в
//! `<домашний каталог>/.ssh/authorized_keys`. Отсюда два следствия, оба
//! намеренные:
//!
//! * **в живую систему (загруженную с носителя) войти нельзя вовсе** — на
//!   образе initrd нет ни учётных записей, ни домашних каталогов, и класть их
//!   туда нельзя: этот образ уезжает в выпущенный ISO, а ключ, попавший в
//!   выпуск, пускает в систему всех, кто её скачал;
//! * **root не входит по сети никогда** — записи `root` в `/etc/passwd` нет,
//!   установщик её не пишет, и это ровно то, что советуют всем настоящим
//!   серверам SSH.
//!
//! Файл ключей проверяется так же, как это делает OpenSSH: он и каталоги над
//! ним обязаны принадлежать этому пользователю (или root) и не быть открытыми
//! на запись кому попало. Ключ, лежащий в каталоге, куда может писать чужой, —
//! это не разрешение владельца, а разрешение того, кто туда пишет.
//!
//! # Права проверяет он сам, и вот почему
//!
//! Команды сеанса исполняются **внутри** `sshd`, то есть от имени root: своей
//! задачей их не запустить, потому что перенаправить вывод чужой программы в
//! сокет нечем — каналов (`pipe`) в системе пока нет. Поэтому там, где команда
//! трогает файл, `sshd` спрашивает разрешение сам: проходит путь по каталогам и
//! сверяет режим с `uid`/`gid` того, кого впустили. Правило, которое из этого
//! следует, сформулировано и проверяется стендом: **по сети видно ровно то же,
//! что видно этому человеку за терминалом машины, — ни байтом больше.**
//!
//! Настоящий ответ на тот же вопрос — запускать `/bin/…` от имени вошедшего и
//! читать её вывод через канал. Это отдельная фаза (38b в дорожной карте):
//! нужны `pipe` и перенаправление при `spawn`. Выдавать сегодняшний набор
//! встроенных команд за оболочку нельзя, поэтому `help` говорит об этом прямо.
//!
//! # SFTP (фаза 38c)
//!
//! Запрос `subsystem sftp` запускает `/bin/sftp-server` от имени вошедшего, и
//! сервер дальше только возит байты между каналом и этой программой (см.
//! [`run_sftp`]). Протокол разбирает она, а не мы: разбор чужих байтов и
//! проверка прав остаются у задачи с правами одного человека.
//!
//! # Ключ хоста
//!
//! Тридцать два байта в `/etc/ssh_host_ed25519_key`, права `0600`. Формат свой,
//! а не OpenSSH: их формат — это PEM с внутренним шифрованием, разбирать
//! который ради тридцати двух байт незачем. Ключ создаётся при первом запуске
//! из системного источника случайности, и **в журнале говорится, какого он
//! качества**: на машине без аппаратного генератора это ключ, собранный из
//! дрожания прерываний, и человек имеет право об этом знать.
//!
//! Ключ лежит на разделе состояния и потому переживает обновление системы —
//! иначе каждое обновление меняло бы отпечаток машины, и любой клиент встречал
//! бы её предупреждением о подмене.
//!
//! # Про размер буферов
//!
//! RFC 4253 требует уметь принимать пакет с содержимым до 32768 байт. Здесь
//! буфер [`BUFFER`] меньше, и это осознанный предел: программа живёт в окне
//! 1,5 МиБ, кучи у неё нет, а стек — 32 КиБ на всю работу. Пакет длиннее буфера
//! обрывает соединение с записью в журнал — то есть заметно, а не молча. По той
//! же причине большие буферы здесь статические, а не на стеке.

#![no_std]
#![no_main]

use ssh::auth;
use ssh::wire::{Reader, Writer};
use ssh::{Error, Transport};
use user_abi::Stat;
use user_progs::{
    ERR_AGAIN, KIND_DIRECTORY, KIND_FILE, Line, Path, accept, bind, close, close_socket, create,
    error, exit, launch, listen, open, pipe, random, read, recv, send, shutdown, sleep_ms, stat,
    stream, stream_state, uptime_ms, wait, write, yield_now,
};

/// Порт, на котором ждёт сервер.
const PORT: u16 = 22;

/// Где лежит ключ хоста.
const HOST_KEY_PATH: &str = "/etc/ssh_host_ed25519_key";

/// Имя файла учётных записей.
///
/// Не путь: настройки с фазы 39 ищутся сначала в `/etc`, потом в эталоне образа
/// (см. [`user_progs::config_path`]). Эталонного `passwd` система не выпускает
/// намеренно — учётная запись это не умолчание, — но искать настройку особым
/// способом ради одного файла значило бы завести второе правило, которое рано
/// или поздно разойдётся с первым.
const PASSWD: &str = "passwd";

/// Где лежат учётные записи на этой машине.
///
/// Спрашивается каждый раз, а не запоминается при старте: два вызова `stat`
/// стоят пренебрежимо мало, а запомненный путь означал бы, что положенный позже
/// `/etc/passwd` не замечается до перезапуска службы.
fn passwd_path() -> user_progs::Path {
    user_progs::config_path(PASSWD)
        .unwrap_or_else(|| user_progs::Path::from("/etc/passwd").unwrap_or_default())
}

/// Размер приёмного и передающего буферов.
///
/// Пакет наибольшего размера, который согласен принять транспорт
/// ([`ssh::MAX_PACKET`]), плюс поле длины и подпись. До фазы 38c здесь стояло
/// 8 КиБ, и этого хватало разговору построчной оболочки; SFTP же пишет файл
/// кусками по 32 КиБ, и пакет с таким куском либо не помещался бы, либо
/// дробился бы на восемь, каждый со своим шифрованием и подписью.
const BUFFER: usize = 36_000;

/// Сколько ждать байт, прежде чем проверить состояние соединения.
const IDLE_MS: u64 = 5;

/// Сколько всего отводится на рукопожатие и вход.
///
/// Клиент, подключившийся и замолчавший, не должен занимать сервер: соединение
/// обслуживается одно за раз.
const HANDSHAKE_TIMEOUT_MS: u64 = 30_000;

/// Сколько сеанс может молчать, прежде чем его закроют.
///
/// Отсчёт начинается заново после каждого пакета: человек, читающий вывод, не
/// шлёт ничего, и обрывать его на середине чтения было бы хамством.
const SESSION_TIMEOUT_MS: u64 = 300_000;

/// Сколько ждать прощания клиента после того, как сеанс закрыт с нашей стороны.
const GOODBYE_TIMEOUT_MS: u64 = 10_000;

/// Сколько неудачных попыток входа терпеть.
///
/// Столько же по умолчанию у OpenSSH. Число нужно не против перебора ключей —
/// перебрать Ed25519 нельзя, — а против клиента, у которого в агенте десяток
/// ключей и который переберёт их все, занимая единственное соединение.
const MAX_AUTH_ATTEMPTS: u32 = 6;

/// Номер канала с нашей стороны. Канал всегда один, поэтому номер постоянный.
const CHANNEL_ID: u32 = 0;

/// Сколько байт мы готовы принять в канал, не подтверждая приёма.
const OUR_WINDOW: u32 = 32 * 1024;

/// Наибольший пакет канала, который мы согласны принять.
///
/// 32 КиБ — столько просит OpenSSH и столько пишет за раз клиент SFTP. Четыре
/// килобайта (как было до фазы 38c) стоили бы восьми пакетов на один кусок
/// файла.
const OUR_MAX_PACKET: u32 = 32 * 1024;

/// Сколько байт вывода копится, прежде чем уехать пакетом.
const STAGE: usize = 512;

/// Сколько байт файла (`/etc/passwd`, `authorized_keys`) читается целиком.
const FILE_LIMIT: usize = 4096;

/// Приёмный буфер: то, что пришло с провода и ещё не разобрано.
static mut INPUT: [u8; BUFFER] = [0u8; BUFFER];
/// Сколько байт в приёмном буфере ждут разбора.
///
/// Хранится между вызовами, и это не оптимизация. Клиент шлёт `KEXINIT` и
/// `KEX_ECDH_INIT` одним куском, и TCP отдаёт их одним чтением: читатель,
/// который после разбора первого пакета начинает с пустого буфера, теряет
/// второй — а клиент его больше не пришлёт и будет ждать ответа до своего
/// таймаута. Ровно так это и выглядело: алгоритмы согласованы, и тишина.
static mut FILLED: usize = 0;
/// Разобранное содержимое последнего пакета.
///
/// Отдельно от приёмного буфера потому, что после разбора в нём остаётся хвост
/// — начало следующего пакета, — и его надо сдвинуть к началу, не потеряв то,
/// что вызывающий сейчас читает.
static mut PAYLOAD: [u8; BUFFER] = [0u8; BUFFER];
/// Буфер под собираемый пакет.
static mut OUTPUT: [u8; BUFFER] = [0u8; BUFFER];
/// Буфер под пакет в оболочке: заголовок, набивка, подпись.
///
/// Статический с фазы 38c: пока пакет был 8 КиБ, он жил на стеке функции
/// отправки, а 36 КиБ в кадре при стеке программы в 64 КиБ — это охранная
/// страница при первом же глубоком вызове.
static mut FRAMED: [u8; BUFFER + 64] = [0u8; BUFFER + 64];
/// Буфер под прочитанный файл: `/etc/passwd` или `authorized_keys`.
///
/// Статический, а не на стеке: стека у программы 32 КиБ на всё, и четыре
/// килобайта в кадре, живущем во время отправки пакета (а там свой буфер на
/// восемь), — это способ узнать про охранную страницу.
static mut FILE_BUFFER: [u8; FILE_LIMIT] = [0u8; FILE_LIMIT];

#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // The installer's "Components" step (29.11): SSH left unchecked writes
    // /etc/sshd.cfg with `enabled=0`, and the service ends with 0 (the
    // supervisor does not restart it). No file or `enabled=1` - it serves.
    if disabled_by_config() {
        error("sshd: disabled by /etc/sshd.cfg (enabled=0)\n");
        exit(0);
    }
    let Some(host_seed) = host_key() else {
        error("sshd: no host key and cannot make one\n");
        exit(1);
    };

    // 23.12: `port=` of /etc/sshd.cfg («Параметры › Удалённый рабочий стол»).
    let port = configured_port();
    let server = stream();
    if server < 0 || bind(server, port) < 0 || listen(server) < 0 {
        Line::to_log().str("sshd: cannot listen on port ").signed(i64::from(port)).end();
        exit(1);
    }
    Line::to_log().str("sshd: listening on port ").signed(i64::from(port)).end();
    // Кого вообще можно впустить, видно до первого соединения — и сказать об
    // этом лучше сразу. Система без учётных записей молча отказывает всем, и
    // «сервер работает, но не пускает» — худший из способов это узнать.
    announce_accounts();

    loop {
        let client = accept(server);
        if client == ERR_AGAIN {
            sleep_ms(IDLE_MS);
            continue;
        }
        if client < 0 {
            Line::to_log()
                .str("sshd: accept failed with code ")
                .signed(client)
                .end();
            sleep_ms(100);
            continue;
        }

        error("sshd: client connected\n");
        serve(client, host_seed);
        close_socket(client);
        error("sshd: client gone\n");
    }
}

/// Прочитать ключ хоста, а если его нет — создать.
fn host_key() -> Option<[u8; 32]> {
    let mut seed = [0u8; 32];

    let fd = open(HOST_KEY_PATH);
    if fd >= 0 {
        let read_bytes = read(fd, &mut seed);
        close(fd);
        if read_bytes == 32 {
            Line::to_log()
                .str("sshd: host key read from ")
                .str(HOST_KEY_PATH)
                .end();
            return Some(seed);
        }
        // Файл есть, но не тот. Перезаписывать чужой файл молча нельзя: это
        // может быть чей угодно файл, и новый ключ сменил бы отпечаток машины
        // без ведома человека.
        Line::to_log()
            .str("sshd: ")
            .str(HOST_KEY_PATH)
            .str(" is not a 32-byte key; refusing to touch it")
            .end();
        return None;
    }

    if !random(&mut seed) {
        return None;
    }
    // Права `0600` обязательны: ключ хоста — это удостоверение машины, и
    // прочитавший его может выдать себя за неё.
    let fd = create(HOST_KEY_PATH, 0o600);
    let fd = if fd < 0 {
        // Файла нет, а создать не вышло — например, потому что раздел состояния
        // смонтирован только на чтение (безопасный режим). Ключ в памяти
        // работает, но при следующем запуске сменится, и об этом надо сказать.
        error("sshd: cannot save the host key; it will change on the next start\n");
        return Some(seed);
    } else {
        fd
    };
    let written = write(fd, &seed);
    close(fd);
    if written != 32 {
        error("sshd: the host key did not save fully\n");
    } else {
        error("sshd: new host key generated and saved\n");
    }
    Some(seed)
}

/// Сказать в журнал, есть ли вообще кого пускать.
fn announce_accounts() {
    let path = passwd_path();
    match read_file(path.as_str()) {
        Some(len) if len > 0 => {
            Line::to_log()
                .str("sshd: accounts come from ")
                .str(path.as_str())
                .end();
        }
        _ if live_key_bytes() > 0 => {
            error("sshd: live image; 'live' may log in with the keys from the boot stick\n");
        }
        _ => {
            error("sshd: no account file here, so nobody can log in (this is a live image)\n");
        }
    }
}

/// Ключи живой системы (фаза 68o): `authorized_keys`, который загрузчик нашёл
/// в `\FREEOS\authorized_keys` на флешке. Лежат в `FILE_BUFFER`.
fn live_key_bytes() -> usize {
    // SAFETY: буфер статический, программа однопоточная.
    let buffer = unsafe { &mut *(&raw mut FILE_BUFFER) };
    let len = user_progs::live_keys(buffer);
    if len > 0 {
        return len;
    }
    // Ventoy (14.12): загрузчик видит только образ ISO внутри флешки, а не её
    // том exFAT, и `\FREEOS\authorized_keys` до него не доходит. Тогда ключи
    // берутся с тома самой флешки, который ядро смонтировало в `/usb*`.
    // Только для живой системы: на установленной (`passwd` есть) эти ключи
    // ничего не значат — `live_user` проверяет это отдельно.
    for path in LIVE_KEY_FILES {
        if let Some(len) = read_file(path).filter(|&len| len > 0) {
            return len;
        }
    }
    0
}

/// Где ещё лежат ключи живой системы, если загрузчик их не передал.
const LIVE_KEY_FILES: [&str; 8] = [
    "/usb/FREEOS/authorized_keys",
    "/usb1/FREEOS/authorized_keys",
    "/usb2/FREEOS/authorized_keys",
    "/usb3/FREEOS/authorized_keys",
    "/usb/authorized_keys",
    "/usb1/authorized_keys",
    "/usb2/authorized_keys",
    "/usb3/authorized_keys",
];

/// Живая система: учётных записей нет вовсе, а ключи с флешки — есть.
///
/// Тогда пускается один человек — `live`, с правами root, как и тот, кто сидит
/// за терминалом живой системы: правило «по сети видно ровно то же, что за
/// терминалом» соблюдается и здесь. На установленной системе (есть
/// `passwd`) ключи с флешки не значат ничего.
fn live_user(name: &[u8]) -> Option<User> {
    if name != b"live" || read_file(passwd_path().as_str()).is_some_and(|len| len > 0) {
        return None;
    }
    if live_key_bytes() == 0 {
        return None;
    }
    let mut user = User { name: [0; MAX_NAME], name_len: 4, home: [0; MAX_HOME], home_len: 1, uid: 0, gid: 0 };
    user.name[..4].copy_from_slice(b"live");
    user.home[0] = b'/';
    Some(user)
}

/// Обслужить одно соединение от рукопожатия до конца сеанса.
fn serve(client: i64, host_seed: [u8; 32]) {
    let mut kex_seed = [0u8; 32];
    if !random(&mut kex_seed) {
        error("sshd: no randomness for the exchange\n");
        return;
    }
    let mut cookie = [0u8; 16];
    random(&mut cookie);

    let mut transport = Transport::new(host_seed, kex_seed);
    let deadline = uptime_ms() + HANDSHAKE_TIMEOUT_MS;
    // Каждый клиент начинает с чистого буфера: то, что осталось от прошлого, —
    // это чужие байты, и разбирать их как начало нового разговора нельзя.
    unsafe { FILLED = 0 };

    // --- обмен версиями ---------------------------------------------------
    if send_all(client, ssh::VERSION_LINE.as_bytes()).is_none() {
        return;
    }
    let Some((peer, peer_len)) = read_version(client, deadline) else {
        error("sshd: the client never introduced itself\n");
        return;
    };
    // Длина здесь важнее, чем кажется: строка версии клиента входит в хеш
    // обмена **как есть**, и нулевой хвост буфера, уехавший туда вместе с ней,
    // даёт подпись, которую клиент честно отвергает — `incorrect signature`.
    // Ровно на это ушла отладка фазы 37: обмен ключами проходил целиком, ключ
    // хоста принимался, и связь обрывалась на последнем шаге.
    if transport.set_peer_version(&peer[..peer_len]).is_err() {
        return;
    }
    error("sshd: version exchanged\n");

    // --- согласование алгоритмов -----------------------------------------
    // SAFETY: программа однопоточная, буферы используются последовательно и
    // только здесь. Ссылка не переживает вызова, внутри которого мог бы
    // возникнуть второй заимствователь.
    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let len = match transport.write_kexinit(cookie, out) {
        Ok(len) => len,
        Err(_) => return,
    };
    if send_packet(client, &mut transport, len).is_none() {
        return;
    }

    // Дальше три пакета клиента подряд, и порядок их задан протоколом.
    let Some(payload) = read_packet(client, &mut transport, deadline) else {
        return;
    };
    error("sshd: kexinit received\n");
    if let Err(err) = transport.read_kexinit(payload) {
        report("sshd: no common algorithm with this client", err);
        // Отказ говорится вслух: клиент, не знающий curve25519, должен получить
        // причину, а не молчание.
        disconnect(
            client,
            &mut transport,
            ssh::DISCONNECT_KEY_EXCHANGE_FAILED,
            "no algorithm in common",
        );
        return;
    }

    let Some(payload) = read_packet(client, &mut transport, deadline) else {
        return;
    };
    // Разбор и ответ идут в один буфер по очереди: сначала из входного читаем,
    // потом в выходной пишем.
    let mut init = [0u8; 64];
    let payload_len = payload.len().min(init.len());
    init[..payload_len].copy_from_slice(&payload[..payload_len]);

    error("sshd: ecdh init received\n");
    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let len = match transport.reply_to_kex(&init[..payload_len], out) {
        Ok(len) => len,
        Err(err) => {
            report("sshd: the key exchange failed", err);
            disconnect(
                client,
                &mut transport,
                ssh::DISCONNECT_KEY_EXCHANGE_FAILED,
                "key exchange failed",
            );
            return;
        }
    };
    if send_packet(client, &mut transport, len).is_none() {
        return;
    }
    error("sshd: ecdh reply sent\n");

    // --- переход на шифрование -------------------------------------------
    let out = unsafe { &mut *(&raw mut OUTPUT) };
    out[0] = ssh::MSG_NEWKEYS;
    if send_packet(client, &mut transport, 1).is_none() {
        return;
    }
    let Some(payload) = read_packet(client, &mut transport, deadline) else {
        error("sshd: no newkeys from the client\n");
        return;
    };
    if payload.first() != Some(&ssh::MSG_NEWKEYS) {
        error("sshd: the client did not switch keys\n");
        return;
    }
    transport.enable_encryption();
    error("sshd: encrypted, curve25519-sha256 with chacha20-poly1305\n");

    session(client, &mut transport, deadline);
}

// --- сеанс -------------------------------------------------------------------

/// Открытый канал сеанса.
struct Channel {
    /// Номер канала с той стороны — его называют во всех сообщениях канала.
    peer: u32,
    /// Сколько байт нам ещё разрешено отправить.
    window: u32,
    /// Наибольший пакет, который согласен принять клиент.
    max_packet: u32,
    /// Сколько байт клиента принято с последней прибавки окна.
    consumed: u32,
    /// Сеанс построчный: команды приходят в канал, а не одной строкой в `exec`.
    interactive: bool,
    /// Незаконченная строка ввода.
    line: [u8; 256],
    line_len: usize,
}

impl Channel {
    fn new(peer: u32, window: u32, max_packet: u32) -> Self {
        Self {
            peer,
            window,
            max_packet,
            consumed: 0,
            interactive: false,
            line: [0u8; 256],
            line_len: 0,
        }
    }
}

/// Чем кончилась одна попытка входа.
enum Attempt {
    /// Впустили.
    Accepted(User),
    /// «Такой ключ подойдёт?» — это ещё не попытка, а вопрос.
    Query,
    /// Не впустили.
    Refused,
    /// Клиент нарушил протокол; разговаривать дальше не о чем.
    Fatal,
}

/// Разговор после того, как ключи установлены.
///
/// Порядок здесь задан RFC 4252 и 4254 и обязателен: сначала запрос службы,
/// потом вход, и только потом каналы. Канал, открытый до входа, — это не
/// вольность клиента, а попытка обойти проверку, и отвечать на неё надо
/// разрывом.
fn session(client: i64, transport: &mut Transport, handshake_deadline: u64) {
    let mut user: Option<User> = None;
    let mut attempts = 0u32;
    let mut channel: Option<Channel> = None;
    let mut finished = false;

    loop {
        // Срок ожидания зависит от того, чего мы ждём. До входа — общий срок
        // рукопожатия; в сеансе — своя тишина на каждый пакет; после закрытия
        // канала — только прощание клиента.
        let deadline = if finished {
            uptime_ms() + GOODBYE_TIMEOUT_MS
        } else if user.is_some() {
            uptime_ms() + SESSION_TIMEOUT_MS
        } else {
            handshake_deadline
        };

        let Some(payload) = read_packet(client, transport, deadline) else {
            return;
        };
        let Some(kind) = payload.first().copied() else {
            return;
        };

        match kind {
            ssh::MSG_SERVICE_REQUEST => {
                if !accept_service(client, transport, payload) {
                    return;
                }
            }
            ssh::MSG_USERAUTH_REQUEST => {
                if user.is_some() {
                    // RFC 4252 §5.1: после успеха такие запросы игнорируются.
                    // Не отказ и не разрыв — именно тишина, иначе клиент,
                    // отправивший второй запрос вдогонку, получил бы отказ уже
                    // после того, как его впустили.
                    continue;
                }
                match authenticate(client, transport, payload) {
                    Attempt::Accepted(accepted) => {
                        let mut line = Line::to_log();
                        line.str("sshd: ").str(accepted.name());
                        if accepted.name() == "live" && accepted.uid == 0 {
                            line.str(" authenticated with a key from the boot stick");
                        } else {
                            line.str(" authenticated with a key from ")
                                .str(accepted.home())
                                .str("/.ssh/authorized_keys");
                        }
                        line.end();
                        let out = unsafe { &mut *(&raw mut OUTPUT) };
                        out[0] = ssh::MSG_USERAUTH_SUCCESS;
                        if send_packet(client, transport, 1).is_none() {
                            return;
                        }
                        user = Some(accepted);
                    }
                    Attempt::Query => {}
                    Attempt::Refused => {
                        attempts += 1;
                        if attempts >= MAX_AUTH_ATTEMPTS {
                            error("sshd: too many failed attempts, closing\n");
                            disconnect(
                                client,
                                transport,
                                ssh::DISCONNECT_NO_MORE_AUTH,
                                "too many failed attempts",
                            );
                            return;
                        }
                    }
                    Attempt::Fatal => return,
                }
            }
            ssh::MSG_CHANNEL_OPEN => {
                if user.is_none() {
                    error("sshd: a channel before the login; closing\n");
                    disconnect(
                        client,
                        transport,
                        ssh::DISCONNECT_PROTOCOL_ERROR,
                        "authenticate first",
                    );
                    return;
                }
                match open_channel(client, transport, payload, channel.is_some()) {
                    Some(opened) => channel = Some(opened),
                    None => {
                        // Отказ уже отправлен; соединение живёт дальше — клиент
                        // вправе попробовать другой тип канала.
                    }
                }
            }
            ssh::MSG_CHANNEL_REQUEST => {
                let (Some(user), Some(open)) = (user.as_ref(), channel.as_mut()) else {
                    error("sshd: a channel request without a channel\n");
                    return;
                };
                match channel_request(client, transport, payload, user, open) {
                    Some(true) => {}
                    Some(false) => {
                        channel = None;
                        finished = true;
                    }
                    None => return,
                }
            }
            ssh::MSG_CHANNEL_DATA => {
                let (Some(user), Some(open)) = (user.as_ref(), channel.as_mut()) else {
                    continue;
                };
                match channel_data(client, transport, payload, user, open) {
                    Some(true) => {}
                    Some(false) => {
                        channel = None;
                        finished = true;
                    }
                    None => return,
                }
            }
            ssh::MSG_CHANNEL_EOF => {
                // Клиент закрыл свой ввод. Для построчного сеанса это конец
                // разговора — ровно как `Ctrl-D` в терминале.
                let Some(open) = channel.as_mut() else {
                    continue;
                };
                if open.interactive {
                    if finish_channel(client, transport, open, 0).is_none() {
                        return;
                    }
                    channel = None;
                    finished = true;
                }
            }
            ssh::MSG_CHANNEL_CLOSE => {
                if let Some(open) = channel.as_ref() {
                    // Отвечаем своим закрытием: канал закрыт, когда закрыты обе
                    // половины, и клиент ждёт подтверждения.
                    let out = unsafe { &mut *(&raw mut OUTPUT) };
                    let mut writer = Writer::new(out);
                    writer.byte(ssh::MSG_CHANNEL_CLOSE);
                    writer.u32(open.peer);
                    let len = writer.len();
                    send_packet(client, transport, len);
                }
                channel = None;
                finished = true;
            }
            ssh::MSG_CHANNEL_WINDOW_ADJUST => {
                let mut reader = Reader::new(&payload[1..]);
                let (Some(_), Some(more)) = (reader.u32(), reader.u32()) else {
                    return;
                };
                if let Some(open) = channel.as_mut() {
                    open.window = open.window.saturating_add(more);
                }
            }
            ssh::MSG_GLOBAL_REQUEST => {
                // Обычно это `keepalive@openssh.com` или проброс порта. Первое
                // требует ответа, второго здесь нет; общий отказ годится обоим.
                let mut reader = Reader::new(&payload[1..]);
                let want_reply = reader.string().is_some() && reader.byte() == Some(1);
                if want_reply {
                    let out = unsafe { &mut *(&raw mut OUTPUT) };
                    out[0] = ssh::MSG_REQUEST_FAILURE;
                    if send_packet(client, transport, 1).is_none() {
                        return;
                    }
                }
            }
            ssh::MSG_DISCONNECT => {
                error("sshd: the client said goodbye\n");
                return;
            }
            ssh::MSG_IGNORE | ssh::MSG_DEBUG | ssh::MSG_UNIMPLEMENTED => {}
            other => {
                // Неизвестное сообщение — не повод рвать связь: протокол прямо
                // предусматривает ответ «не умею», и клиент продолжит.
                let out = unsafe { &mut *(&raw mut OUTPUT) };
                out[0] = ssh::MSG_UNIMPLEMENTED;
                out[1..5].copy_from_slice(&0u32.to_be_bytes());
                if send_packet(client, transport, 5).is_none() {
                    return;
                }
                Line::to_log()
                    .str("sshd: unimplemented message ")
                    .signed(i64::from(other))
                    .end();
            }
        }
    }
}

/// Подтвердить запрос службы. `false` — разговаривать дальше не о чем.
fn accept_service(client: i64, transport: &mut Transport, payload: &[u8]) -> bool {
    let mut reader = Reader::new(&payload[1..]);
    let Some(service) = reader.string() else {
        return false;
    };
    // Служба у нас одна. Подтвердить чужое имя значило бы согласиться на
    // разговор, которого мы не понимаем.
    if service != auth::SERVICE_USERAUTH.as_bytes() {
        // Имя печатается целиком, а не «не та служба»: клиент вправе спросить
        // что угодно, и разница между «спросил чужое» и «мы прочитали не то»
        // видна только по самому имени.
        let mut line = Line::to_log();
        line.str("sshd: the client asked for a service we do not have: '");
        for byte in service.iter().take(64) {
            let shown = [if byte.is_ascii_graphic() || *byte == b' ' { *byte } else { b'?' }];
            // SAFETY: подставляется либо печатный ASCII, либо '?'.
            line.str(unsafe { core::str::from_utf8_unchecked(&shown) });
        }
        line.str("'").end();
        disconnect(
            client,
            transport,
            ssh::DISCONNECT_PROTOCOL_ERROR,
            "no such service",
        );
        return false;
    }

    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(ssh::MSG_SERVICE_ACCEPT);
    // В подтверждении называется та же служба, о которой спросили: клиент
    // сверяет имя и разрывает соединение, если ему подтвердили не то.
    writer.string(auth::SERVICE_USERAUTH.as_bytes());
    if !writer.ok() {
        return false;
    }
    let len = writer.len();
    if send_packet(client, transport, len).is_none() {
        return false;
    }
    error("sshd: service accepted\n");
    true
}

/// Разобрать попытку входа и ответить на неё.
fn authenticate(client: i64, transport: &mut Transport, payload: &[u8]) -> Attempt {
    let Some(request) = auth::parse_request(payload) else {
        error("sshd: the login request does not parse\n");
        return Attempt::Fatal;
    };
    if request.service != auth::SERVICE.as_bytes() {
        error("sshd: the login is for a service we do not have\n");
        disconnect(
            client,
            transport,
            ssh::DISCONNECT_PROTOCOL_ERROR,
            "no such service",
        );
        return Attempt::Fatal;
    }

    // Метод `none` клиент присылает первым всегда: так он узнаёт список того,
    // чем можно продолжать. Отказ на него — это не отказ во входе, а ответ.
    if request.method != b"publickey" {
        let mut line = Line::to_log();
        line.str("sshd: login method ");
        wire_text(&mut line, request.method);
        line.str(" refused; only publickey is offered").end();
        return match refuse(client, transport) {
            Some(()) if request.method == b"none" => Attempt::Query,
            Some(()) => Attempt::Refused,
            None => Attempt::Fatal,
        };
    }
    if request.algorithm != auth::KEY_ALGORITHM.as_bytes() {
        let mut line = Line::to_log();
        line.str("sshd: key algorithm ");
        wire_text(&mut line, request.algorithm);
        line.str(" is not one we check").end();
        return finish_refusal(client, transport);
    }
    let Some(key) = auth::key_from_blob(request.key_blob) else {
        error("sshd: the key does not parse\n");
        return finish_refusal(client, transport);
    };
    let live = live_user(request.user);
    let Some(user) = live.or_else(|| find_user(request.user)) else {
        // Имя не называется в ответе клиенту — ему и так известно, что он
        // прислал, — но в журнал машины оно попадает: это единственный след
        // того, кто и подо что стучался.
        let mut line = Line::to_log();
        line.str("sshd: no account named ");
        wire_text(&mut line, request.user);
        line.str(" in ").str(passwd_path().as_str()).end();
        return finish_refusal(client, transport);
    };
    let authorized = if live.is_some() {
        let len = live_key_bytes();
        // SAFETY: буфер статический, программа однопоточная.
        let keys = unsafe { &(&raw const FILE_BUFFER).as_ref().unwrap()[..len] };
        let ok = auth::authorized(keys, &key);
        if !ok {
            error("sshd: this key is not among the keys from the boot stick\n");
        }
        ok
    } else {
        key_authorized(&user, &key)
    };
    if !authorized {
        return finish_refusal(client, transport);
    }

    if !request.has_signature {
        // Вопрос «годится ли такой ключ?». Ответ на него не пускает никуда:
        // клиент спрашивает, чтобы не заставлять человека трогать все ключи
        // подряд, — а вход будет со следующим пакетом, уже с подписью.
        let out = unsafe { &mut *(&raw mut OUTPUT) };
        let mut writer = Writer::new(out);
        writer.byte(ssh::MSG_USERAUTH_PK_OK);
        writer.string(request.algorithm);
        writer.string(request.key_blob);
        if !writer.ok() {
            return Attempt::Fatal;
        }
        let len = writer.len();
        if send_packet(client, transport, len).is_none() {
            return Attempt::Fatal;
        }
        error("sshd: this key would be accepted; asking for a signature\n");
        return Attempt::Query;
    }

    // Подписанное включает идентификатор сеанса, поэтому подпись годится ровно
    // для этого соединения и ни для какого другого.
    let mut scratch = [0u8; 512];
    if !auth::verify(&request, transport.session_id(), &mut scratch) {
        error("sshd: the signature does not check out\n");
        return finish_refusal(client, transport);
    }
    Attempt::Accepted(user)
}

/// Отказать во входе, назвав то, чем можно продолжать.
fn refuse(client: i64, transport: &mut Transport) -> Option<()> {
    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(ssh::MSG_USERAUTH_FAILURE);
    // Вход по паролю не появится никогда — в `/etc/passwd` лежит не то, что
    // можно проверять по сети (см. заголовок).
    writer.string(b"publickey");
    // Частичный успех — это про многофакторный вход, которого здесь нет.
    writer.byte(0);
    if !writer.ok() {
        return None;
    }
    let len = writer.len();
    send_packet(client, transport, len)
}

/// Отказ, посчитанный попыткой.
fn finish_refusal(client: i64, transport: &mut Transport) -> Attempt {
    match refuse(client, transport) {
        Some(()) => Attempt::Refused,
        None => Attempt::Fatal,
    }
}

/// Открыть канал сеанса. `None` — отказали (и сказали об этом клиенту).
fn open_channel(
    client: i64,
    transport: &mut Transport,
    payload: &[u8],
    busy: bool,
) -> Option<Channel> {
    let mut reader = Reader::new(&payload[1..]);
    let kind = reader.string()?;
    let peer = reader.u32()?;
    let window = reader.u32()?;
    let max_packet = reader.u32()?;

    let reason = if kind != b"session" {
        Some((ssh::OPEN_UNKNOWN_CHANNEL_TYPE, "only session channels are served"))
    } else if busy {
        // Один канал за раз — не упрощение, а следствие устройства: команда
        // исполняется внутри сервера и занимает его целиком, поэтому второй
        // канал всё равно ждал бы первого, но клиент об этом не узнал бы.
        Some((ssh::OPEN_RESOURCE_SHORTAGE, "one session at a time"))
    } else {
        None
    };

    if let Some((code, text)) = reason {
        Line::to_log()
            .str("sshd: channel refused: ")
            .str(text)
            .end();
        let out = unsafe { &mut *(&raw mut OUTPUT) };
        let mut writer = Writer::new(out);
        writer.byte(ssh::MSG_CHANNEL_OPEN_FAILURE);
        writer.u32(peer);
        writer.u32(code);
        writer.string(text.as_bytes());
        writer.string(b"");
        if writer.ok() {
            let len = writer.len();
            send_packet(client, transport, len);
        }
        return None;
    }

    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(ssh::MSG_CHANNEL_OPEN_CONFIRMATION);
    writer.u32(peer);
    writer.u32(CHANNEL_ID);
    writer.u32(OUR_WINDOW);
    writer.u32(OUR_MAX_PACKET);
    if !writer.ok() {
        return None;
    }
    let len = writer.len();
    send_packet(client, transport, len)?;
    error("sshd: session channel opened\n");
    Some(Channel::new(peer, window, max_packet))
}

/// Ответить на запрос в канале.
///
/// `Some(true)` — канал жив дальше, `Some(false)` — сеанс закончен, `None` —
/// соединение потеряно.
fn channel_request(
    client: i64,
    transport: &mut Transport,
    payload: &[u8],
    user: &User,
    channel: &mut Channel,
) -> Option<bool> {
    let mut reader = Reader::new(&payload[1..]);
    let _recipient = reader.u32()?;
    let kind = reader.string()?;
    let want_reply = reader.byte()? != 0;

    match kind {
        b"exec" => {
            let command = reader.string()?;
            if want_reply {
                reply_to_request(client, transport, channel.peer, true)?;
            }
            let mut line = Line::to_log();
            line.str("sshd: exec '");
            wire_text(&mut line, command);
            line.str("' for ").str(user.name()).end();
            let status = run_in_channel(client, transport, channel, user, command);
            finish_channel(client, transport, channel, status)?;
            Some(false)
        }
        b"shell" => {
            if want_reply {
                reply_to_request(client, transport, channel.peer, true)?;
            }
            channel.interactive = true;
            Line::to_log()
                .str("sshd: interactive session for ")
                .str(user.name())
                .end();
            let mut sink = Sink::new(client, transport, channel);
            sink.out("FossAi: commands here run inside sshd; 'help' lists them.\n");
            sink.out(PROMPT);
            sink.finish(channel);
            Some(true)
        }
        // Подсистема `sftp` (фаза 38c): файлы туда и обратно штатным клиентом.
        // Другой подсистемы нет, и чужое имя получает отказ — так же, как
        // неизвестный запрос ниже.
        b"subsystem" => {
            let name = reader.string()?;
            if name != b"sftp" {
                if want_reply {
                    reply_to_request(client, transport, channel.peer, false)?;
                }
                let mut line = Line::to_log();
                line.str("sshd: subsystem '");
                wire_text(&mut line, name);
                line.str("' refused; only sftp is served").end();
                return Some(true);
            }
            run_sftp(client, transport, channel, user, want_reply)
        }
        // Псевдотерминала здесь нет, и притворяться, что есть, нельзя: клиент,
        // получивший согласие, переключит свой терминал в неструктурированный
        // режим и станет ждать от нас управляющих последовательностей. Честный
        // отказ он переживает — и говорит об этом одной строкой.
        _ => {
            if want_reply {
                reply_to_request(client, transport, channel.peer, false)?;
            }
            let mut line = Line::to_log();
            line.str("sshd: channel request '");
            wire_text(&mut line, kind);
            line.str("' refused").end();
            Some(true)
        }
    }
}

/// Принять данные, пришедшие в канал: это ввод построчного сеанса.
fn channel_data(
    client: i64,
    transport: &mut Transport,
    payload: &[u8],
    user: &User,
    channel: &mut Channel,
) -> Option<bool> {
    let mut reader = Reader::new(&payload[1..]);
    let _recipient = reader.u32()?;
    let data = reader.string()?;

    // Окно приёма: клиент вправе слать, пока не выберет объявленное. Прибавка
    // отправляется заранее, на половине, — иначе клиент, приславший ровно окно,
    // замолчал бы до нашего ответа.
    channel.consumed = channel.consumed.saturating_add(data.len() as u32);
    if channel.consumed * 2 >= OUR_WINDOW {
        let out = unsafe { &mut *(&raw mut OUTPUT) };
        let mut writer = Writer::new(out);
        writer.byte(ssh::MSG_CHANNEL_WINDOW_ADJUST);
        writer.u32(channel.peer);
        writer.u32(channel.consumed);
        let len = writer.len();
        send_packet(client, transport, len)?;
        channel.consumed = 0;
    }

    if !channel.interactive {
        // Ввод для `exec`: команде читать его нечем, и молча копить его в
        // памяти было бы хуже, чем не принимать.
        return Some(true);
    }

    for byte in data {
        match byte {
            b'\n' => {
                let mut line = [0u8; 256];
                let len = channel.line_len;
                line[..len].copy_from_slice(&channel.line[..len]);
                channel.line_len = 0;

                let trimmed = trim(&line[..len]);
                if trimmed == b"exit" || trimmed == b"logout" {
                    finish_channel(client, transport, channel, 0)?;
                    return Some(false);
                }
                let mut sink = Sink::new(client, transport, channel);
                // Код завершения построчный сеанс не показывает: показывать его
                // было бы нечем — переменных здесь нет, а печатать число после
                // каждой команды не делает ни одна оболочка.
                let _status = run_command(trimmed, user, &mut sink);
                sink.out(PROMPT);
                sink.finish(channel);
            }
            // Возврат каретки приезжает от клиентов, работающих через терминал.
            // Он часть перевода строки, а не ввода.
            b'\r' => {}
            byte => {
                if channel.line_len < channel.line.len() {
                    channel.line[channel.line_len] = *byte;
                    channel.line_len += 1;
                }
                // Строка длиннее буфера обрезается молча только здесь: сказать
                // об этом можно лишь в ответе на неё, а ответ ещё не начат.
            }
        }
    }
    Some(true)
}

/// Ответить на запрос в канале согласием или отказом.
fn reply_to_request(
    client: i64,
    transport: &mut Transport,
    peer: u32,
    accepted: bool,
) -> Option<()> {
    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(if accepted {
        ssh::MSG_CHANNEL_SUCCESS
    } else {
        ssh::MSG_CHANNEL_FAILURE
    });
    writer.u32(peer);
    if !writer.ok() {
        return None;
    }
    let len = writer.len();
    send_packet(client, transport, len)
}

/// Закрыть канал: код завершения, конец вывода, закрытие.
///
/// Порядок обязателен. `exit-status` после `close` клиент уже не прочитает, и
/// команда, отработавшая с ошибкой, выглядела бы у него успешной — а `ssh` в
/// чужом скрипте проверяет именно код.
fn finish_channel(
    client: i64,
    transport: &mut Transport,
    channel: &Channel,
    status: u32,
) -> Option<()> {
    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(ssh::MSG_CHANNEL_REQUEST);
    writer.u32(channel.peer);
    writer.string(b"exit-status");
    // Ответа не ждут: на `exit-status` его не бывает.
    writer.byte(0);
    writer.u32(status);
    if !writer.ok() {
        return None;
    }
    let len = writer.len();
    send_packet(client, transport, len)?;

    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(ssh::MSG_CHANNEL_EOF);
    writer.u32(channel.peer);
    let len = writer.len();
    send_packet(client, transport, len)?;

    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(ssh::MSG_CHANNEL_CLOSE);
    writer.u32(channel.peer);
    let len = writer.len();
    send_packet(client, transport, len)?;

    Line::to_log()
        .str("sshd: session closed with status ")
        .signed(i64::from(status))
        .end();
    Some(())
}

/// Выполнить команду `exec` и вернуть её код завершения.
fn run_in_channel(
    client: i64,
    transport: &mut Transport,
    channel: &mut Channel,
    user: &User,
    command: &[u8],
) -> u32 {
    let mut sink = Sink::new(client, transport, channel);
    let status = run_command(trim(command), user, &mut sink);
    sink.finish(channel);
    status
}

/// Приглашение построчного сеанса.
const PROMPT: &str = "freeos-ssh> ";

// --- вывод в канал -----------------------------------------------------------

/// Куда команда пишет свой вывод.
///
/// Копит в буфере и отправляет пакетами: канал — это не файл, у каждой отправки
/// есть цена (шифрование, подпись, системный вызов), и печать по полю на пакет
/// превратила бы `ls` в сотню пакетов.
struct Sink<'a> {
    client: i64,
    transport: &'a mut Transport,
    peer: u32,
    /// Сколько ещё разрешено отправить. Копия окна канала: она меняется по ходу
    /// и возвращается на место в [`Sink::finish`].
    window: u32,
    max_packet: u32,
    staging: [u8; STAGE],
    len: usize,
    /// 0 — обычный вывод, [`ssh::EXTENDED_DATA_STDERR`] — поток ошибок.
    stream: u32,
    broken: bool,
    truncated: bool,
}

impl<'a> Sink<'a> {
    fn new(client: i64, transport: &'a mut Transport, channel: &Channel) -> Self {
        Self {
            client,
            transport,
            peer: channel.peer,
            window: channel.window,
            max_packet: channel.max_packet,
            staging: [0u8; STAGE],
            len: 0,
            stream: 0,
            broken: false,
            truncated: false,
        }
    }

    /// Дописать вывод и вернуть каналу его окно.
    fn finish(mut self, channel: &mut Channel) {
        self.flush();
        if self.truncated {
            error("sshd: the client's window filled up; output was cut\n");
        }
        channel.window = self.window;
    }

    fn out(&mut self, text: &str) {
        self.switch(0);
        self.push(text.as_bytes());
    }

    fn out_bytes(&mut self, data: &[u8]) {
        self.switch(0);
        self.push(data);
    }

    fn err(&mut self, text: &str) {
        self.switch(ssh::EXTENDED_DATA_STDERR);
        self.push(text.as_bytes());
    }

    fn num(&mut self, value: u64) {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        let mut rest = value;
        loop {
            at -= 1;
            digits[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        self.push(&digits[at..]);
    }

    /// Права восьмеричной записью, как их показывает `ls`.
    fn switch(&mut self, stream: u32) {
        if self.stream != stream {
            self.flush();
            self.stream = stream;
        }
    }

    fn push(&mut self, mut data: &[u8]) {
        while !data.is_empty() {
            if self.len == STAGE {
                self.flush();
                if self.broken {
                    return;
                }
            }
            let take = (STAGE - self.len).min(data.len());
            self.staging[self.len..self.len + take].copy_from_slice(&data[..take]);
            self.len += take;
            data = &data[take..];
        }
    }

    fn flush(&mut self) {
        if self.len == 0 {
            return;
        }
        if self.broken {
            self.len = 0;
            return;
        }

        let mut at = 0usize;
        while at < self.len {
            // Порция не должна превысить ни окна собеседника, ни объявленного
            // им предела пакета, ни нашего буфера. Заголовок канала — тринадцать
            // байт с запасом; отнимаем их, а не подгоняем впритык.
            let room = (self.len - at)
                .min(self.window as usize)
                .min(self.max_packet.saturating_sub(64) as usize)
                .min(BUFFER - 64);
            if room == 0 {
                // Окно кончилось. Ждать прибавки посреди вывода нечем: пакеты
                // читает тот же цикл, который сейчас нас вызвал. Вывод
                // обрывается, и об этом говорится вслух.
                self.truncated = true;
                break;
            }

            let len = {
                let out = unsafe { &mut *(&raw mut OUTPUT) };
                let mut writer = Writer::new(out);
                if self.stream == 0 {
                    writer.byte(ssh::MSG_CHANNEL_DATA);
                    writer.u32(self.peer);
                } else {
                    writer.byte(ssh::MSG_CHANNEL_EXTENDED_DATA);
                    writer.u32(self.peer);
                    writer.u32(self.stream);
                }
                writer.string(&self.staging[at..at + room]);
                if !writer.ok() {
                    self.broken = true;
                    break;
                }
                writer.len()
            };
            if send_packet(self.client, self.transport, len).is_none() {
                self.broken = true;
                break;
            }
            self.window -= room as u32;
            at += room;
        }
        self.len = 0;
    }
}

// --- команды -----------------------------------------------------------------

/// Выполнить одну команду сеанса. Возвращает код завершения.
///
/// Разбор строки простейший: слова через пробел, без кавычек и без подстановок.
/// Это не оболочка и не притворяется ею — кавычки без оболочки создали бы
/// впечатление, что здесь есть и всё остальное.
fn run_command(line: &[u8], user: &User, sink: &mut Sink<'_>) -> u32 {
    let (word, rest) = split_word(line);
    match word {
        b"" => 0,
        b"help" => {
            help(sink);
            0
        }
        b"whoami" => {
            sink.out(user.name());
            sink.out("\n");
            0
        }
        b"id" => {
            sink.out("uid=");
            sink.num(u64::from(user.uid));
            sink.out("(");
            sink.out(user.name());
            sink.out(") gid=");
            sink.num(u64::from(user.gid));
            sink.out(" home=");
            sink.out(user.home());
            sink.out("\n");
            0
        }
        b"uptime" => {
            sink.out("up ");
            sink.num(uptime_ms());
            sink.out(" ms\n");
            0
        }
        b"echo" => {
            sink.out_bytes(rest);
            sink.out("\n");
            0
        }
        b"exit" | b"logout" => 0,
        // Команда оболочки ядра (фаза 68o): `kernel dmesg`, `kernel pci`… —
        // только root, ядро проверяет само.
        b"kernel" => {
            let Ok(text) = core::str::from_utf8(rest) else {
                sink.err("sshd: the command is not valid UTF-8\n");
                return 2;
            };
            // SAFETY: буфер статический, программа однопоточная; файловый
            // буфер здесь не занят.
            let out = unsafe { &mut *(&raw mut KERNEL_OUT) };
            let len = user_progs::kernel_command(text.trim(), out);
            if len < 0 {
                sink.err("sshd: the kernel refused the command\n");
                return 1;
            }
            sink.out_bytes(&out[..len as usize]);
            0
        }
        // Всё остальное — программа из `/bin`, запущенная от имени вошедшего.
        // Это и есть фаза 38b: `ls` и `cat` больше не живут внутри сервера со
        // своей проверкой прав, а являются теми же самыми программами, которые
        // человек запускает за терминалом.
        _ => run_program(line, user, sink),
    }
}

/// Запустить программу из `/bin` и переложить её вывод в канал SSH.
///
/// # Кто проверяет права
///
/// Ядро. Программа исполняется от имени вошедшего (`uid`/`gid` из `passwd`), и
/// каждый её `open` спрашивается у файловой системы так же, как спрашивается за
/// терминалом. До этой фазы права проверял сам `sshd` — своим кодом, второй в
/// системе проверкой, — и это было главным, что фаза убрала: две проверки
/// расходятся молча, а расходятся они всегда.
///
/// # Почему стандартный ввод — закрытый канал
///
/// Потому что альтернатива хуже. Оставить программе терминал машины значило бы
/// отдать ей нажатия человека, который сидит за этой машиной; кормить её из
/// сети — переписать разбор пакетов так, чтобы он шёл **во время** работы
/// программы. Закрытый канал даёт честный конец файла на первом же чтении: это
/// то же самое, что `< /dev/null`, и об этом сказано в `help`.
fn run_program(line: &[u8], user: &User, sink: &mut Sink<'_>) -> u32 {
    let Ok(text) = core::str::from_utf8(line) else {
        sink.err("sshd: the command is not valid UTF-8\n");
        return 2;
    };
    let text = text.trim();

    // Имя без косой черты — программа из `/bin`. Это весь наш поиск программ, и
    // он назван вслух: одного каталога достаточно, а переменная окружения
    // потребовала бы окружения, которого в этой системе пока нет.
    let mut command = Path::new();
    let placed = if text.starts_with('/') {
        command.push(text)
    } else {
        command.push("/bin/") && command.push(text)
    };
    if !placed {
        sink.err("sshd: the command line is too long\n");
        return 2;
    }

    // Два канала: по одному программа отдаёт вывод, второй закрывается сразу и
    // служит ей стандартным вводом — то есть концом файла.
    let Ok((out_read, out_write)) = pipe() else {
        sink.err("sshd: out of memory for a pipe\n");
        return 1;
    };
    let Ok((in_read, in_write)) = pipe() else {
        close(out_read);
        close(out_write);
        sink.err("sshd: out of memory for a pipe\n");
        return 1;
    };

    let task = launch(command.as_str(), Some((user.uid, user.gid)), in_read, out_write);

    // Свои копии концов закрываются **сразу после запуска** и до первого
    // чтения. Пока сервер держит пишущий конец, он сам является тем живым
    // писателем, которого ждёт читатель, — и конца файла не наступит никогда,
    // а выглядеть это будет как зависшая команда.
    close(out_write);
    close(in_read);
    close(in_write);

    if task < 0 {
        close(out_read);
        sink.err("sshd: cannot run ");
        sink.err(command.as_str());
        sink.err("\n");
        // 127 — тот же код, которым отвечает на ненайденную команду всякий Unix.
        return 127;
    }

    let mut buffer = [0u8; 512];
    loop {
        let got = read(out_read, &mut buffer);
        if got > 0 {
            sink.out_bytes(&buffer[..got as usize]);
            continue;
        }
        if got == 0 {
            // Конец файла: писателей у канала не осталось, то есть программа
            // закончилась и её вывод забран весь.
            break;
        }
        if got == ERR_AGAIN {
            // Программе пока нечего сказать. Уступка, а не сон на канале:
            // ждать здесь нельзя — на другом конце сокет, и сеанс обязан
            // оставаться живым.
            sleep_ms(2);
            continue;
        }
        sink.err("sshd: reading the program's output failed\n");
        break;
    }
    close(out_read);

    let code = wait(task);
    if code < 0 { 1 } else { code as u32 }
}

// --- подсистема sftp -----------------------------------------------------------

/// Сколько байт клиента мы готовы держать, пока программа их не забрала.
///
/// Это же окно, которое объявляется клиенту на время SFTP. Прибавка окна
/// отправляется не по приходу байт, а по их **доставке** в канал к программе:
/// так клиент не может прислать больше, чем помещается в [`PENDING`], и
/// медленный диск тормозит клиента, а не переполняет сервер.
const SFTP_WINDOW: usize = 128 * 1024;

/// Байты клиента, ещё не отданные программе.
static mut PENDING: [u8; SFTP_WINDOW] = [0u8; SFTP_WINDOW];

/// Сколько кругов без дела крутиться уступками, прежде чем уснуть.
///
/// Сон здесь — это тик таймера, 10 мс, а канал к программе — четыре килобайта.
/// Засыпая после каждого куска, сервер упирался бы в 400 КиБ/с при любом
/// диске и любой сети. Уступка отдаёт процессор программе и возвращается
/// сразу; уснуть стоит, только когда долго не происходит ничего.
const SPIN_BEFORE_SLEEP: u32 = 64;

/// Обслужить подсистему `sftp`: запустить `/bin/sftp-server` от имени
/// вошедшего и возить байты между ним и каналом, пока одна из сторон не
/// закончит.
///
/// # Почему программой, а не здесь
///
/// Сервер исполняется от root, и каждый `open` внутри него проверялся бы по
/// правам root. Та же причина, по которой фаза 38b выселила отсюда `ls` и
/// `cat`; подробности — в заголовке `sftp-server.rs`.
///
/// # Двое, которых ждут сразу
///
/// Клиент и программа. Ждать одного, уснув на нём, нельзя: программа, чей
/// канал вывода полон, стоит и не читает ввод; клиент, чьё окно кончилось,
/// ждёт прибавки и не шлёт запросов. Поэтому цикл смотрит на всех по очереди и
/// ничего не ждёт сам — и всякий раз, когда никто ничего не сделал, уступает
/// процессор.
fn run_sftp(
    client: i64,
    transport: &mut Transport,
    channel: &mut Channel,
    user: &User,
    want_reply: bool,
) -> Option<bool> {
    let mut command = Path::new();
    if !(command.push("/bin/sftp-server ") && command.push(user.home())) {
        if want_reply {
            reply_to_request(client, transport, channel.peer, false)?;
        }
        return Some(true);
    }

    let Ok((out_read, out_write)) = pipe() else {
        error("sshd: out of memory for a pipe\n");
        if want_reply {
            reply_to_request(client, transport, channel.peer, false)?;
        }
        return Some(true);
    };
    let Ok((in_read, in_write)) = pipe() else {
        close(out_read);
        close(out_write);
        error("sshd: out of memory for a pipe\n");
        if want_reply {
            reply_to_request(client, transport, channel.peer, false)?;
        }
        return Some(true);
    };
    let task = launch(command.as_str(), Some((user.uid, user.gid)), in_read, out_write);
    // Концы программы закрываются сразу: пока сервер держит пишущий конец её
    // вывода, конца файла на нём не наступит никогда — сервер сам и есть тот
    // писатель, которого ждут.
    close(out_write);
    close(in_read);
    if task < 0 {
        close(out_read);
        close(in_write);
        error("sshd: cannot start /bin/sftp-server\n");
        if want_reply {
            reply_to_request(client, transport, channel.peer, false)?;
        }
        return Some(true);
    }
    if want_reply {
        reply_to_request(client, transport, channel.peer, true)?;
    }
    Line::to_log().str("sshd: sftp for ").str(user.name()).end();

    let mut pump = Pump {
        in_write: Some(in_write),
        out_read,
        start: 0,
        end: 0,
        // Сколько клиенту ещё можно прислать по нашему окну. Канал открыт с
        // окном [`OUR_WINDOW`]; то, что пришло до подсистемы, из него уже
        // вычтено.
        allowance: OUR_WINDOW.saturating_sub(channel.consumed) as usize,
        client_eof: false,
    };
    let outcome = pump.run(client, transport, channel);
    // Что бы ни случилось, программа обязана закончиться: закрытый ввод даёт
    // ей конец файла, закрытый вывод — отказ записи. Ждать её после этого
    // безопасно — ей больше нечего ждать самой.
    if let Some(fd) = pump.in_write.take() {
        close(fd);
    }
    close(pump.out_read);
    let code = wait(task);
    let status = if code < 0 { 1 } else { code as u32 };
    match outcome {
        Finish::Exited => {
            finish_channel(client, transport, channel, status)?;
            Some(false)
        }
        Finish::ClosedByClient => {
            error("sshd: sftp channel closed by the client\n");
            Some(false)
        }
        Finish::Lost => None,
    }
}

/// Чем кончилась подсистема.
enum Finish {
    /// Программа закончилась; канал закрываем мы, с кодом завершения.
    Exited,
    /// Клиент закрыл канал сам; наше закрытие уже отправлено.
    ClosedByClient,
    /// Соединения больше нет, или клиент нарушил протокол.
    Lost,
}

/// Состояние перекачки между каналом SSH и программой.
struct Pump {
    /// Конец канала к программе. `None` — уже закрыт: клиент прислал `EOF`.
    in_write: Option<i64>,
    out_read: i64,
    /// Недоставленные байты — `PENDING[start..end]`.
    start: usize,
    end: usize,
    /// Сколько клиент ещё вправе прислать, не дожидаясь прибавки окна.
    allowance: usize,
    client_eof: bool,
}

impl Pump {
    fn run(&mut self, client: i64, transport: &mut Transport, channel: &mut Channel) -> Finish {
        // SAFETY: программа однопоточная, буфер берётся только здесь.
        let pending = unsafe { &mut *(&raw mut PENDING) };
        let mut idle = 0u32;
        let mut quiet_since = uptime_ms();

        loop {
            let mut progress = false;

            // 1. Всё, что пришло от клиента.
            loop {
                let payload = match poll_packet(client, transport) {
                    Polled::Packet(payload) => payload,
                    Polled::Nothing => break,
                    Polled::Closed => return Finish::Lost,
                };
                progress = true;
                match self.packet(client, transport, channel, payload, pending) {
                    Some(None) => {}
                    Some(Some(finish)) => return finish,
                    None => return Finish::Lost,
                }
            }

            // 2. Байты клиента — в канал к программе. Запись не ждёт: полный
            // канал отвечает `ERR_AGAIN`, и остаток ждёт следующего круга.
            if let Some(fd) = self.in_write {
                while self.start < self.end {
                    let wrote = write(fd, &pending[self.start..self.end]);
                    if wrote > 0 {
                        self.start += wrote as usize;
                        progress = true;
                        continue;
                    }
                    if wrote != ERR_AGAIN {
                        // Читателя нет: программа закончилась. Недоставленное
                        // выбрасывается — отдавать его некому, — а конец её
                        // вывода увидит шаг 4.
                        self.start = self.end;
                        close(fd);
                        self.in_write = None;
                    }
                    break;
                }
            }
            if self.start == self.end {
                self.start = 0;
                self.end = 0;
            } else if self.start > 0 && pending.len() - self.end < OUR_MAX_PACKET as usize {
                pending.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            }
            // Клиент сказал всё, и всё доставлено — программе конец ввода.
            if self.client_eof && self.start == self.end {
                if let Some(fd) = self.in_write.take() {
                    close(fd);
                }
            }

            // 3. Прибавка окна — по доставленному, а не по пришедшему.
            let held = self.end - self.start;
            if !self.client_eof && self.allowance + held < SFTP_WINDOW / 2 {
                let more = SFTP_WINDOW - self.allowance - held;
                let out = unsafe { &mut *(&raw mut OUTPUT) };
                let mut writer = Writer::new(out);
                writer.byte(ssh::MSG_CHANNEL_WINDOW_ADJUST);
                writer.u32(channel.peer);
                writer.u32(more as u32);
                let len = writer.len();
                if send_packet(client, transport, len).is_none() {
                    return Finish::Lost;
                }
                self.allowance += more;
            }

            // 4. Ответы программы — клиенту, пока его окно позволяет. Пакет
            // собирается прямо в `OUTPUT`: заголовок канала — девять байт, и
            // данные читаются из канала сразу на своё место.
            while channel.window > 0 {
                let room = (channel.window as usize)
                    .min(channel.max_packet.saturating_sub(64) as usize)
                    .min(OUR_MAX_PACKET as usize);
                if room == 0 {
                    break;
                }
                let out = unsafe { &mut *(&raw mut OUTPUT) };
                let mut got = 0usize;
                let mut ended = false;
                while got < room {
                    let read_now = read(self.out_read, &mut out[9 + got..9 + room]);
                    if read_now > 0 {
                        got += read_now as usize;
                        continue;
                    }
                    if read_now != ERR_AGAIN {
                        // Ноль — конец файла: программа закончилась и её вывод
                        // забран весь. Ошибка чтения значит то же самое.
                        ended = true;
                    }
                    break;
                }
                if got > 0 {
                    out[0] = ssh::MSG_CHANNEL_DATA;
                    out[1..5].copy_from_slice(&channel.peer.to_be_bytes());
                    out[5..9].copy_from_slice(&(got as u32).to_be_bytes());
                    if send_packet(client, transport, 9 + got).is_none() {
                        return Finish::Lost;
                    }
                    channel.window -= got as u32;
                    progress = true;
                }
                if ended {
                    return Finish::Exited;
                }
                if got < room {
                    break;
                }
            }

            if progress {
                idle = 0;
                quiet_since = uptime_ms();
            } else {
                if uptime_ms().saturating_sub(quiet_since) >= SESSION_TIMEOUT_MS {
                    error("sshd: the sftp session went quiet\n");
                    return Finish::Lost;
                }
                idle += 1;
                if idle < SPIN_BEFORE_SLEEP {
                    yield_now();
                } else {
                    sleep_ms(1);
                }
            }
        }
    }

    /// Разобрать один пакет. `Some(None)` — продолжать, `Some(Some(_))` —
    /// подсистема кончилась, `None` — соединение потеряно.
    fn packet(
        &mut self,
        client: i64,
        transport: &mut Transport,
        channel: &mut Channel,
        payload: &[u8],
        pending: &mut [u8; SFTP_WINDOW],
    ) -> Option<Option<Finish>> {
        let kind = *payload.first()?;
        let mut reader = Reader::new(&payload[1..]);
        match kind {
            ssh::MSG_CHANNEL_DATA => {
                let _recipient = reader.u32()?;
                let data = reader.string()?;
                // Окно — не пожелание: клиент, прислав больше разрешённого,
                // либо сломан, либо проверяет, что будет. Принять лишнее
                // значило бы писать за конец буфера.
                if data.len() > self.allowance {
                    error("sshd: the client overran the sftp window; closing\n");
                    disconnect(
                        client,
                        transport,
                        ssh::DISCONNECT_PROTOCOL_ERROR,
                        "window exceeded",
                    );
                    return None;
                }
                // Место под всё разрешённое клиенту есть всегда — шаг 3 держит
                // `allowance + held == SFTP_WINDOW`, — но есть оно в буфере
                // целиком, а не обязательно в его хвосте: голова уже слита в
                // канал программы, а уплотняет буфер шаг 2, и то лишь когда
                // хвост короче пакета. За один круг шага 1 приходит несколько
                // пакетов подряд, и второй из них в хвост не влезал — клиента
                // выкидывали за «превышение окна», которого не было. Стенд
                // ловил это на aarch64, где канал к `sftp-server` отвечает
                // `ERR_AGAIN` дольше.
                if data.len() > pending.len() - self.end && self.start > 0 {
                    pending.copy_within(self.start..self.end, 0);
                    self.end -= self.start;
                    self.start = 0;
                }
                if data.len() > pending.len() - self.end {
                    error("sshd: the client overran the sftp window; closing\n");
                    disconnect(
                        client,
                        transport,
                        ssh::DISCONNECT_PROTOCOL_ERROR,
                        "window exceeded",
                    );
                    return None;
                }
                if self.client_eof || self.in_write.is_none() {
                    // Данные после своего же `EOF` — нарушение; программа, чей
                    // ввод закрыт, их не прочтёт. Окно всё равно тратится.
                    self.allowance -= data.len();
                    return Some(None);
                }
                pending[self.end..self.end + data.len()].copy_from_slice(data);
                self.end += data.len();
                self.allowance -= data.len();
            }
            ssh::MSG_CHANNEL_WINDOW_ADJUST => {
                let _recipient = reader.u32()?;
                let more = reader.u32()?;
                channel.window = channel.window.saturating_add(more);
            }
            ssh::MSG_CHANNEL_EOF => self.client_eof = true,
            ssh::MSG_CHANNEL_CLOSE => {
                let out = unsafe { &mut *(&raw mut OUTPUT) };
                let mut writer = Writer::new(out);
                writer.byte(ssh::MSG_CHANNEL_CLOSE);
                writer.u32(channel.peer);
                let len = writer.len();
                send_packet(client, transport, len)?;
                return Some(Some(Finish::ClosedByClient));
            }
            ssh::MSG_CHANNEL_REQUEST => {
                let _recipient = reader.u32()?;
                let _kind = reader.string()?;
                if reader.byte()? != 0 {
                    reply_to_request(client, transport, channel.peer, false)?;
                }
            }
            ssh::MSG_GLOBAL_REQUEST => {
                let want_reply = reader.string().is_some() && reader.byte() == Some(1);
                if want_reply {
                    let out = unsafe { &mut *(&raw mut OUTPUT) };
                    out[0] = ssh::MSG_REQUEST_FAILURE;
                    send_packet(client, transport, 1)?;
                }
            }
            ssh::MSG_DISCONNECT => {
                error("sshd: the client said goodbye during sftp\n");
                return None;
            }
            ssh::MSG_IGNORE
            | ssh::MSG_DEBUG
            | ssh::MSG_UNIMPLEMENTED
            | ssh::MSG_CHANNEL_EXTENDED_DATA => {}
            _ => {
                let out = unsafe { &mut *(&raw mut OUTPUT) };
                out[0] = ssh::MSG_UNIMPLEMENTED;
                out[1..5].copy_from_slice(&0u32.to_be_bytes());
                send_packet(client, transport, 5)?;
            }
        }
        Some(None)
    }
}

fn help(sink: &mut Sink<'_>) {
    sink.out(
        "Anything that is not listed below runs as a program from /bin, started\n\
         under this account. Its permissions are checked by the kernel, not by\n\
         this server -- 'cat /root/notes.txt' is refused by the same code that\n\
         refuses it at the terminal. Standard input is an empty pipe: a program\n\
         reads end-of-file at once, as if it were started with < /dev/null.\n\
         \n  help            this list\
         \n  whoami          the account this session belongs to\
         \n  id              its uid, gid and home directory\
         \n  uptime          milliseconds since the machine started\
         \n  echo <text>     the text back\
         \n  kernel <cmd>    a kernel shell command (dmesg, pci, usb, irq...), root only\
         \n  exit            end the session\
         \n\
         \n  ls /etc         a directory, by the program in /bin\
         \n  cat <path>      a file, if the kernel lets this account read it\n",
    );
}

// --- учётные записи ----------------------------------------------------------

/// Вывод команды ядра (`kernel …`).
static mut KERNEL_OUT: [u8; user_abi::KERNEL_COMMAND_OUT] = [0; user_abi::KERNEL_COMMAND_OUT];

/// Наибольшая длина имени, которую мы храним.
const MAX_NAME: usize = 32;
/// Наибольшая длина домашнего каталога.
const MAX_HOME: usize = 96;

/// Учётная запись, от имени которой идёт сеанс.
#[derive(Clone, Copy)]
struct User {
    name: [u8; MAX_NAME],
    name_len: usize,
    home: [u8; MAX_HOME],
    home_len: usize,
    uid: u32,
    gid: u32,
}

impl User {
    fn name(&self) -> &str {
        // SAFETY: при разборе принимаются только печатные ASCII-байты.
        unsafe { core::str::from_utf8_unchecked(&self.name[..self.name_len]) }
    }

    fn home(&self) -> &str {
        // SAFETY: то же.
        unsafe { core::str::from_utf8_unchecked(&self.home[..self.home_len]) }
    }
}

/// Найти учётную запись по имени.
///
/// Формат строки — `name:uid:gid:mode:home:algorithm:salt:digest`, тот же, что
/// пишет установщик и читает ядро. Поля про пароль не читаются вовсе: пароль
/// здесь не проверяется никогда.
fn find_user(name: &[u8]) -> Option<User> {
    if name.is_empty() || name.len() > MAX_NAME {
        return None;
    }
    let len = read_file(passwd_path().as_str())?;
    // SAFETY: буфер статический, программа однопоточная, и `find_user` не
    // вызывается изнутри работы с ним.
    let text = unsafe { &(&raw const FILE_BUFFER).as_ref().unwrap()[..len] };

    for line in text.split(|byte| *byte == b'\n') {
        let line = trim(line);
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let mut fields = line.split(|byte| *byte == b':');
        let field_name = fields.next()?;
        if field_name != name {
            continue;
        }
        let uid = parse_u32(fields.next()?)?;
        let gid = parse_u32(fields.next()?)?;
        let _mode = fields.next()?;
        let home = fields.next()?;

        // Учётная запись с нулевым uid по сети не пускается: `root` не входит
        // снаружи, и это не наша строгость, а общее правило для всякого сервера
        // SSH. Заодно оно означает, что никакая испорченная строка не даст
        // сеансу прав суперпользователя.
        if uid == 0 {
            Line::to_log()
                .str("sshd: refusing a root account from ")
                .str(passwd_path().as_str())
                .end();
            return None;
        }
        if home.is_empty() || home[0] != b'/' || home.len() > MAX_HOME {
            return None;
        }
        if !field_name.iter().all(|byte| byte.is_ascii_graphic())
            || !home.iter().all(|byte| byte.is_ascii_graphic())
        {
            return None;
        }

        let mut user = User {
            name: [0u8; MAX_NAME],
            name_len: field_name.len(),
            home: [0u8; MAX_HOME],
            home_len: home.len(),
            uid,
            gid,
        };
        user.name[..field_name.len()].copy_from_slice(field_name);
        user.home[..home.len()].copy_from_slice(home);
        return Some(user);
    }
    None
}

/// Записан ли ключ в `authorized_keys` этого пользователя.
///
/// Проверяется не только содержимое файла, но и то, кому он принадлежит и кто
/// вправе в него писать, — так же, как это делает OpenSSH (`StrictModes`).
/// Ключ, лежащий в каталоге, открытом на запись посторонним, — это разрешение,
/// выданное не владельцем.
fn key_authorized(user: &User, key: &[u8; 32]) -> bool {
    let mut path = Path::new();
    if !path.push(user.home()) {
        return false;
    }
    if !trustworthy(path.as_str(), user, KIND_DIRECTORY) {
        return false;
    }
    if !path.join(".ssh") {
        return false;
    }
    if !trustworthy(path.as_str(), user, KIND_DIRECTORY) {
        return false;
    }
    if !path.join("authorized_keys") {
        return false;
    }
    if !trustworthy(path.as_str(), user, KIND_FILE) {
        return false;
    }

    let Some(len) = read_file(path.as_str()) else {
        Line::to_log()
            .str("sshd: cannot read ")
            .str(path.as_str())
            .end();
        return false;
    };
    // SAFETY: буфер статический, программа однопоточная; учётная запись уже
    // скопирована из него в `User`.
    let file = unsafe { &(&raw const FILE_BUFFER).as_ref().unwrap()[..len] };
    if auth::authorized(file, key) {
        return true;
    }
    Line::to_log()
        .str("sshd: this key is not in ")
        .str(path.as_str())
        .end();
    false
}

/// Годится ли узел на пути к ключам: тот ли это тип, тот ли владелец, не открыт
/// ли он на запись посторонним.
fn trustworthy(path: &str, user: &User, kind: u32) -> bool {
    let mut meta = Stat::default();
    if stat(path, &mut meta) < 0 {
        Line::to_log().str("sshd: no ").str(path).end();
        return false;
    }
    if meta.kind != kind {
        Line::to_log()
            .str("sshd: ")
            .str(path)
            .str(" is not what it should be")
            .end();
        return false;
    }
    if meta.uid != 0 && meta.uid != user.uid {
        Line::to_log()
            .str("sshd: ")
            .str(path)
            .str(" belongs to somebody else; refusing to trust it")
            .end();
        return false;
    }
    if meta.mode & 0o022 != 0 {
        Line::to_log()
            .str("sshd: ")
            .str(path)
            .str(" is writable by others; refusing to trust it")
            .end();
        return false;
    }
    true
}

// --- мелочи ------------------------------------------------------------------

/// `/etc/sshd.cfg` says `enabled=0` (or `no`/`off`).
fn disabled_by_config() -> bool {
    let Some(len) = read_file("/etc/sshd.cfg") else { return false };
    // SAFETY: буфер статический, программа однопоточная.
    let text = unsafe { &(&raw const FILE_BUFFER).as_ref().unwrap()[..len] };
    text.split(|&b| b == b'\n').any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        matches!(line.strip_prefix(b"enabled="), Some(b"0" | b"no" | b"off"))
    })
}

/// `port=` of `/etc/sshd.cfg` (23.12), [`PORT`] without it.
fn configured_port() -> u16 {
    let Some(len) = read_file("/etc/sshd.cfg") else { return PORT };
    // SAFETY: буфер статический, программа однопоточная.
    let text = unsafe { &(&raw const FILE_BUFFER).as_ref().unwrap()[..len] };
    text.split(|&b| b == b'\n')
        .find_map(|line| {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let value = core::str::from_utf8(line.strip_prefix(b"port=")?).ok()?;
            value.trim().parse::<u16>().ok().filter(|port| *port > 0)
        })
        .unwrap_or(PORT)
}

/// Прочитать файл целиком в статический буфер. Возвращает длину.
fn read_file(path: &str) -> Option<usize> {
    let fd = open(path);
    if fd < 0 {
        return None;
    }
    // SAFETY: буфер статический, программа однопоточная.
    let buffer = unsafe { &mut *(&raw mut FILE_BUFFER) };
    let mut filled = 0usize;
    loop {
        if filled == buffer.len() {
            // Файл длиннее буфера. Прочитанный кусок использовать нельзя: он
            // может обрываться посреди строки ключа, и такой ключ не совпадёт
            // ни с чем — то есть отказ будет выглядеть как чужой ключ.
            close(fd);
            Line::to_log()
                .str("sshd: ")
                .str(path)
                .str(" is too big to read")
                .end();
            return None;
        }
        let got = read(fd, &mut buffer[filled..]);
        if got <= 0 {
            break;
        }
        filled += got as usize;
    }
    close(fd);
    Some(filled)
}

/// Разобрать десятичное число.
fn parse_u32(text: &[u8]) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    let mut value = 0u32;
    for byte in text {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add(u32::from(byte - b'0'))?;
    }
    Some(value)
}

/// Отрезать пробелы с обоих концов.
fn trim(text: &[u8]) -> &[u8] {
    let start = text
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(start, |at| at + 1);
    &text[start..end]
}

/// Разбить строку на первое слово и остаток.
fn split_word(line: &[u8]) -> (&[u8], &[u8]) {
    let line = trim(line);
    match line.iter().position(|byte| *byte == b' ' || *byte == b'\t') {
        Some(at) => (&line[..at], trim(&line[at..])),
        None => (line, &line[line.len()..]),
    }
}

/// Дописать в строку журнала то, что пришло с провода.
///
/// Байты недоверенные, поэтому не-UTF-8 не печатается вовсе: управляющая
/// последовательность, пришедшая снаружи и попавшая в терминал человека, —
/// это уже не диагностика.
fn wire_text(line: &mut Line, data: &[u8]) {
    match core::str::from_utf8(data) {
        Ok(text) if text.bytes().all(|byte| byte.is_ascii_graphic() || byte == b' ') => {
            line.str(text);
        }
        _ => {
            line.str("<unprintable>");
        }
    }
}

/// Отправить сообщение о разрыве и закрыть свою половину.
fn disconnect(client: i64, transport: &mut Transport, reason: u32, text: &str) {
    let out = unsafe { &mut *(&raw mut OUTPUT) };
    let mut writer = Writer::new(out);
    writer.byte(ssh::MSG_DISCONNECT);
    writer.u32(reason);
    writer.string(text.as_bytes());
    writer.string(b"");
    if !writer.ok() {
        return;
    }
    let len = writer.len();
    send_packet(client, transport, len);
    shutdown(client);
}

/// Собрать пакет из первых `len` байт выходного буфера и отправить.
fn send_packet(client: i64, transport: &mut Transport, len: usize) -> Option<()> {
    // Содержимое лежит в начале `OUTPUT`, а пакет собирается вокруг него —
    // поэтому нужен второй буфер: заголовок, набивка и подпись не помещаются
    // «на месте».
    // SAFETY: см. `serve`; `FRAMED` берётся только здесь, и ссылка на него не
    // переживает вызова.
    let payload = unsafe { &(&raw const OUTPUT).as_ref().unwrap()[..len] };
    let framed = unsafe { &mut *(&raw mut FRAMED) };
    let total = transport.seal_packet(payload, framed).ok()?;
    send_all(client, &framed[..total])
}

/// Прочитать один пакет целиком. Возвращает срез содержимого.
fn read_packet<'a>(client: i64, transport: &mut Transport, deadline: u64) -> Option<&'a [u8]> {
    loop {
        match poll_packet(client, transport) {
            Polled::Packet(payload) => return Some(payload),
            Polled::Closed => return None,
            Polled::Nothing => {
                if uptime_ms() >= deadline {
                    error("sshd: the client went quiet\n");
                    return None;
                }
                sleep_ms(IDLE_MS);
            }
        }
    }
}

/// Что дал один взгляд на соединение.
enum Polled<'a> {
    /// Пакет целиком: срез содержимого.
    Packet(&'a [u8]),
    /// Целого пакета пока нет, но соединение живо.
    Nothing,
    /// Соединение кончилось или пакет не разбирается; причина уже в журнале.
    Closed,
}

/// Забрать пакет, если он уже пришёл, — **не дожидаясь** его.
///
/// Отдельно от [`read_packet`] с фазы 38c. Построчному сеансу было что ждать
/// только от клиента, и он спал на сокете. SFTP ждёт двоих сразу — клиента и
/// программу `sftp-server`, — и уснувший на одном не заметил бы, что второй
/// заполнил канал и стоит.
fn poll_packet<'a>(client: i64, transport: &mut Transport) -> Polled<'a> {
    // SAFETY: программа однопоточная, буферы используются последовательно.
    let input = unsafe { &mut *(&raw mut INPUT) };
    let payload_buffer = unsafe { &mut *(&raw mut PAYLOAD) };

    loop {
        // Сколько байт уже лежит в буфере — считая хвост, оставшийся от
        // прошлого пакета. Именно он и был потерян в первой версии: клиент
        // присылает `KEXINIT` и `KEX_ECDH_INIT` одним куском, TCP отдаёт их
        // одним чтением, и читатель, начинающий с пустого буфера, выбрасывал
        // второй пакет. Снаружи это выглядело как «алгоритмы согласованы, и
        // тишина»: обе стороны ждали друг друга.
        let filled = unsafe { FILLED };

        // Сколько нужно — знает транспорт: до шифрования длина видна прямо,
        // после — её приходится расшифровать.
        if let Some(size) = transport.packet_size(&input[..filled]) {
            let size = match size {
                Ok(size) => size,
                Err(err) => {
                    // Первый зашифрованный пакет, разобранный в мусор, — это
                    // почти всегда разошедшиеся ключи, а не испорченная сеть.
                    // Молчаливый выход отсюда стоил бы часа догадок.
                    report("sshd: cannot read the packet length", err);
                    return Polled::Closed;
                }
            };
            if size > input.len() {
                error("sshd: the client sent a packet larger than the buffer\n");
                return Polled::Closed;
            }
            if filled >= size {
                let (payload_len, _) = match transport.open_packet(&mut input[..size]) {
                    Ok(result) => result,
                    Err(err) => {
                        report("sshd: cannot open the packet", err);
                        return Polled::Closed;
                    }
                };
                payload_buffer[..payload_len].copy_from_slice(&input[..payload_len]);
                // Хвост переезжает в начало: это начало следующего пакета, и
                // оно обязано пережить разбор текущего.
                input.copy_within(size..filled, 0);
                unsafe { FILLED = filled - size };

                // Тип пакета — в журнал, но только до шифрования. Рукопожатие
                // SSH это разговор из шести сообщений, и когда одна сторона
                // замолкает, единственный вопрос — на каком именно. В сеансе же
                // таких строк были бы сотни, и полезной среди них ни одной.
                if !transport.is_encrypted() {
                    Line::to_log()
                        .str("sshd: packet type ")
                        .signed(i64::from(payload_buffer[0]))
                        .end();
                }

                // SAFETY: буфер статический и живёт всё время работы программы;
                // вызывающий разбирает содержимое до следующего чтения.
                return Polled::Packet(unsafe {
                    &(&raw const PAYLOAD).as_ref().unwrap()[..payload_len]
                });
            }
        }

        if filled >= input.len() {
            error("sshd: the buffer filled up without a whole packet\n");
            return Polled::Closed;
        }
        let got = recv(client, &mut input[filled..]);
        if got > 0 {
            unsafe { FILLED = filled + got as usize };
            continue;
        }
        // Молчание бывает трёх видов, и лечатся они по-разному: собеседник
        // закрылся, связь оборвана или мы ждём дольше отведённого. Одна строка
        // «ничего не пришло» на все три заставляла бы гадать.
        if got != ERR_AGAIN && got < 0 {
            Line::to_log()
                .str("sshd: recv failed with code ")
                .signed(got)
                .end();
            return Polled::Closed;
        }
        match stream_state(client) {
            Some(state) if state.reset != 0 => {
                error("sshd: the connection was reset\n");
                return Polled::Closed;
            }
            Some(state) if state.peer_closed != 0 => {
                error("sshd: the client closed its side\n");
                return Polled::Closed;
            }
            Some(_) => {}
            None => {
                error("sshd: the connection vanished\n");
                return Polled::Closed;
            }
        }
        return Polled::Nothing;
    }
}

/// Прочитать строку версии клиента: всё до `\r\n`.
fn read_version(client: i64, deadline: u64) -> Option<([u8; 255], usize)> {
    let mut line = [0u8; 255];
    let mut filled = 0usize;

    loop {
        let mut byte = [0u8; 1];
        let got = recv(client, &mut byte);
        if got == 1 {
            if byte[0] == b'\n' {
                // Отрезаем `\r`: в хеш обмена версия входит **без** конца
                // строки, и лишний байт там означает подпись, которая не
                // сойдётся у клиента.
                if filled > 0 && line[filled - 1] == b'\r' {
                    filled -= 1;
                }
                let mut out = [0u8; 255];
                out[..filled].copy_from_slice(&line[..filled]);
                // Длина возвращается **числом**, а не подразумевается по
                // нулевому хвосту: буфер, отданный целиком, однажды уже уехал
                // в хеш обмена вместе с нулями.
                return Some((out, filled));
            }
            if filled < line.len() {
                line[filled] = byte[0];
                filled += 1;
            }
            continue;
        }
        if !still_open(client) || uptime_ms() >= deadline {
            return None;
        }
        sleep_ms(IDLE_MS);
    }
}

/// Отправить всё, дописывая остаток.
fn send_all(client: i64, data: &[u8]) -> Option<()> {
    let mut sent = 0usize;
    while sent < data.len() {
        let wrote = send(client, &data[sent..]);
        if wrote == ERR_AGAIN {
            sleep_ms(IDLE_MS);
            continue;
        }
        if wrote < 0 {
            return None;
        }
        sent += wrote as usize;
    }
    Some(())
}

/// Жив ли ещё собеседник.
fn still_open(client: i64) -> bool {
    match stream_state(client) {
        Some(state) => state.reset == 0 && state.peer_closed == 0,
        None => false,
    }
}

fn report(text: &str, err: Error) {
    let reason = match err {
        Error::BadLength => "bad length",
        Error::BadTag => "bad tag",
        Error::Malformed => "malformed",
        Error::NoCommonAlgorithm => "no common algorithm",
        Error::NoRoom => "no room",
        Error::OutOfOrder => "out of order",
    };
    Line::to_log()
        .str(text)
        .str(" (")
        .str(reason)
        .str(")")
        .end();
}
