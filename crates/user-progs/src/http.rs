//! Клиент HTTP/1.1 и HTTPS: ровно столько, сколько нужно, чтобы забрать файл.
//!
//! # Почему в программе, а не в ядре
//!
//! Потому что качать умеет и третье кольцо: у него есть сокеты, файлы и время.
//! В ядре HTTP оказался бы разбором чужого текста в самом привилегированном
//! месте системы — ради задачи, которая не требует ни одного права ядра. То же
//! и с TLS: проверка цепочки сертификатов — это сотни строк разбора чужого DER,
//! и место им там же, где HTTP.
//!
//! # Что этот клиент умеет и чего не умеет
//!
//! Умеет: `GET`, разбор строки состояния, `Content-Length`, тело потоком —
//! кусками, наружу, не держа его в памяти (образ системы — десятки мегабайт, а
//! кучи у программы нет вовсе). Умеет `https://` — фаза 39a, крейт `tls`.
//! Умеет **переадресацию**, ограниченно (см. ниже).
//!
//! Не умеет — и говорит об этом вслух, а не молчит:
//!
//! * **Разбиение на куски** (`Transfer-Encoding: chunked`). Наш сервер отдаёт
//!   файл с длиной; чужой, отдавший кусками, получит внятный отказ вместо
//!   тела, в котором посреди данных лежат шестнадцатеричные числа.
//! * **HTTP/2**. В `ClientHello` мы прямо называем `http/1.1` расширением ALPN,
//!   чтобы сервер не выбрал то, чего мы не разберём.
//!
//! # Переадресация: почему теперь идём, хотя раньше отказывались
//!
//! В фазе 39 переадресация была запрещена, и довод звучал так: пойти по
//! `Location` автоматически — значит позволить серверу увести клиента куда
//! угодно. Довод остаётся верным ровно до тех пор, пока доверие держится на
//! канале. У нас оно держится на **подписи**: индекс подписан Ed25519, у образа
//! в подписанном индексе записан SHA-256, а контейнер проверяет ядро ключом из
//! `/os-keys`. Сервер, уведший нас в чужое место, добьётся только того, что
//! приедет файл, который не сойдётся с подписью, — и не встанет.
//!
//! А без переадресации не работает то, ради чего фаза и делается: GitHub
//! отдаёт ассеты релиза **только** через два перехода — `releases/latest` на
//! `releases/download/<тег>`, и оттуда на CDN с подписанным адресом.
//!
//! Ограничения всё же есть, и они не про доверие, а про здравый смысл:
//! переходов не больше [`MAX_REDIRECTS`], адрес обязан быть абсолютным, и
//! **с `https://` на `http://` мы не спускаемся**. Последнее — единственное,
//! что здесь про безопасность: понижение канала посреди разговора всегда
//! означает, что кто-то вмешался.
//!
//! # Соединение закрывается сервером
//!
//! В запросе стоит `Connection: close`: одно соединение — один файл. Держать его
//! живым имеет смысл там, где запросов десятки; здесь их три, а поддержка
//! `keep-alive` означала бы уметь понимать, где кончился ответ, ещё одним
//! способом.

use crate::{close, poll, random, read, resolve, sock_info, sockctl, sockfd, uptime_ms, write};
use user_abi::{
    ERR_AGAIN, ERR_IN_PROGRESS, POLL_IN, POLL_OUT, PollFd, SOCKCTL_CONNECT, SOCKCTL_SHUTDOWN,
    SockInfo,
};

/// Сколько ждать установления связи.
const CONNECT_TIMEOUT_MS: u64 = 15_000;

/// Сколько ждать **первого** байта ответа.
///
/// Отдельно от общего срока: сервер, который не ответил вовсе, и сервер,
/// который медленно отдаёт сто мегабайт, — разные неисправности, и говорить о
/// них надо разными словами.
const HEADER_TIMEOUT_MS: u64 = 20_000;

/// Сколько ждать окончания рукопожатия TLS.
///
/// Больше, чем на заголовок: в рукопожатии четыре пересылки, а проверка цепочки
/// из трёх сертификатов RSA на отладочном ядре под эмуляцией занимает секунды —
/// длинная арифметика на четырёх килобитах считается медленно и считается
/// честно.
const HANDSHAKE_TIMEOUT_MS: u64 = 60_000;

/// Сколько ждать продолжения тела, если оно перестало идти.
const BODY_STALL_MS: u64 = 30_000;

/// Сколько ждать места на отправку, прежде чем назвать соединение зависшим.
const SEND_TIMEOUT_MS: u64 = 30_000;

/// Самое долгое одно ожидание данных. Срок у каждого ожидания свой (заголовок,
/// рукопожатие, тело), и проверяется он между ожиданиями, — так что это не
/// срок, а только то, как часто на него оглядываются.
const WAIT_SLICE_MS: u64 = 500;

/// Сколько байт заголовка ответа клиент согласен прочитать.
///
/// Четыре килобайта при десятке нужных строк — запас на чужой сервер, который
/// любит рассказывать о себе, и на длинный `Location`: адрес ассета на CDN
/// GitHub занимает под тысячу знаков вместе с подписью. Предел существует
/// потому, что заголовок приходит **до** того, как стало известно хоть
/// что-нибудь.
///
/// С 03.12 — шестнадцать: GitHub отвечает на `releases/latest/download/…`
/// заголовком в пять с половиной килобайт (одна `Content-Security-Policy` —
/// четыре), а хранилище ассетов — в пять и семь десятых, и запасной канал
/// обновлений и каталога драйверов молча не работал («the answer header is too
/// long to be one»). Буфер — в куче, а не на стеке программы.
const MAX_HEADER: usize = 16 * 1024;

/// Сколько переходов по `Location` клиент готов сделать.
///
/// Четыре при двух нужных для GitHub. Предел существует потому, что цепочку
/// переадресаций выбирает сервер, и без предела она бывает бесконечной.
pub const MAX_REDIRECTS: usize = 4;

/// Сколько знаков помещается в адрес.
///
/// Две тысячи (03.12): `Location` хранилища ассетов GitHub с подписью и JWT —
/// больше тысячи знаков.
pub const MAX_URL: usize = 2048;

/// Чем кончилась попытка забрать файл.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Сокет не завести: их предел на программу.
    NoSocket,
    /// Соединение не установилось: адрес не отвечает.
    NoAnswer,
    /// Связь оборвалась посреди обмена.
    Reset,
    /// Ответ не начинается на `HTTP/1.`.
    NotHttp,
    /// Ответ пришёл, но код не `200`.
    Status(u16),
    /// Заголовок длиннее [`MAX_HEADER`] или без пустой строки в конце.
    HugeHeader,
    /// Сервер отдаёт кусками — этот клиент так не умеет.
    Chunked,
    /// В ответе нет `Content-Length`, а без него неизвестно, дошло ли всё.
    NoLength,
    /// Тело кончилось раньше объявленной длины.
    Short { got: u64, want: u64 },
    /// Тело оказалось длиннее объявленного.
    Long,
    /// Никто ничего не присылает дольше отведённого.
    Timeout,
    /// Тот, кому мы отдаём тело, отказался его принимать (место кончилось).
    SinkFailed,
    /// Адрес не разбирается.
    BadUrl,
    /// Имя не превращается в адрес.
    NoAddress,
    /// Сервер водит по кругу.
    TooManyRedirects,
    /// Сервер переадресует, но не говорит куда.
    NoLocation,
    /// Сервер переадресует с `https://` на `http://`.
    Downgrade,
    /// Адрес `https://`, а доверенных корней программе не дали.
    NoTrust,
    /// Ядро не дало случайных байт: без них ключ соединения не сделать.
    NoRandom,
    /// TLS не договорился.
    Tls(tls::Error),
    /// Просили продолжение файла (`Range`), а сервер отдаёт его целиком
    /// (`200`): докачки он не умеет, начинать придётся с нуля (14.12).
    RangeIgnored,
    /// Сервер ответил `206`, но не тем куском: `Content-Range` начинается не
    /// там, где просили, или общий размер не тот, что обещан.
    BadRange,
}

impl Error {
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::NoSocket => "cannot open a socket",
            Self::NoAnswer => "the server did not answer",
            Self::Reset => "the connection was reset",
            Self::NotHttp => "that answer is not HTTP",
            Self::Status(_) => "the server refused the request",
            Self::HugeHeader => "the answer header is too long to be one",
            Self::Chunked => "the server sends chunks, and this client cannot read them",
            Self::NoLength => "the answer has no Content-Length",
            Self::Short { .. } => "the answer ended early",
            Self::Long => "the answer is longer than it said",
            Self::Timeout => "the server went quiet",
            Self::SinkFailed => "there is nowhere to put what was downloaded",
            Self::BadUrl => "that is not an address this client understands",
            Self::NoAddress => "that name has no address",
            Self::TooManyRedirects => "the server sends us round in circles",
            Self::NoLocation => "the server redirects and does not say where",
            Self::Downgrade => "the server redirects from https to http; refusing",
            Self::NoTrust => "https was asked for and this system was given no trusted roots",
            Self::NoRandom => "the kernel gave no random bytes; refusing to make a key without them",
            Self::Tls(inner) => inner.text(),
            Self::RangeIgnored => "the server ignored the range and sends the whole file",
            Self::BadRange => "the server sent a different part of the file than asked",
        }
    }

    /// The same in Russian, for people (03.12, `sysupdate`). TLS keeps its
    /// own English words after the Russian ones: they name the exact step.
    #[must_use]
    pub const fn text_ru(self) -> &'static str {
        match self {
            Self::NoSocket => "не открыть сокет",
            Self::NoAnswer => "сервер не отвечает",
            Self::Reset => "соединение оборвалось",
            Self::NotHttp => "ответ сервера — не HTTP",
            Self::Status(_) => "сервер отказал в запросе",
            Self::HugeHeader => "заголовок ответа слишком длинный",
            Self::Chunked => "сервер отдаёт кусками, а этот клиент так не умеет",
            Self::NoLength => "в ответе нет Content-Length",
            Self::Short { .. } => "ответ оборвался раньше времени",
            Self::Long => "ответ длиннее объявленного",
            Self::Timeout => "сервер замолчал",
            Self::SinkFailed => "скачанное некуда положить",
            Self::BadUrl => "адрес не разбирается",
            Self::NoAddress => "у этого имени нет адреса (DNS)",
            Self::TooManyRedirects => "сервер водит по кругу переадресациями",
            Self::NoLocation => "сервер переадресует и не говорит куда",
            Self::Downgrade => "сервер переадресует с https на http — отказ",
            Self::NoTrust => "нужен https, а доверенных корней (ca.pem) нет",
            Self::NoRandom => "ядро не дало случайных байт для ключа соединения",
            Self::Tls(_) => "защищённое соединение не установлено",
            Self::RangeIgnored => "сервер не умеет докачку и отдаёт файл целиком",
            Self::BadRange => "сервер прислал не тот кусок файла",
        }
    }

    /// Стоит ли спросить ещё раз (14.12, докачка `sysupdate`): связь
    /// оборвалась, сервер замолчал или занят. Нет — то, что от повтора не
    /// изменится: «нет такого файла», неверный адрес, отказ сертификата.
    #[must_use]
    pub const fn is_transient(self) -> bool {
        match self {
            Self::NoSocket
            | Self::NoAnswer
            | Self::Reset
            | Self::NotHttp
            | Self::HugeHeader
            | Self::Short { .. }
            | Self::Timeout
            | Self::NoAddress
            | Self::NoRandom => true,
            // 408 Request Timeout, 429 Too Many Requests, 5xx: the server is
            // busy or broken right now, not «there is no such file».
            Self::Status(code) => code == 408 || code == 429 || code >= 500,
            // A TLS session cut in the middle (a reset under the record layer)
            // reads as a TLS error; a refused certificate does not change on
            // a retry, but the attempt costs one handshake.
            Self::Tls(_) => true,
            _ => false,
        }
    }
}

/// Что сказал сервер и сколько байт тела приехало.
#[derive(Debug, Clone, Copy)]
pub struct Response {
    pub status: u16,
    pub length: u64,
}

/// Разобранный адрес.
#[derive(Debug, Clone, Copy)]
pub struct Url<'a> {
    pub secure: bool,
    pub host: &'a str,
    pub port: u16,
    /// Путь вместе с запросом; всегда начинается с косой черты.
    pub path: &'a str,
}

/// Разобрать `http://host[:port]/path` или `https://...`.
///
/// Возвращает `None` на всём, что не начинается со схемы: адрес без схемы — это
/// не «по умолчанию HTTP», а строка, о которой неизвестно, что она такое.
#[must_use]
pub fn parse_url(text: &str) -> Option<Url<'_>> {
    let (secure, rest) = if let Some(rest) = text.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = text.strip_prefix("http://") {
        (false, rest)
    } else {
        return None;
    };

    let (authority, path) = match rest.find('/') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return None;
    }
    // Имя пользователя перед адресом (`user@host`) мы не поддерживаем: оно
    // ничего не значит для GET и служит только тем, кто прячет настоящее имя
    // сервера за похожим на него началом строки.
    if authority.contains('@') {
        return None;
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().ok()?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    if host.is_empty() {
        return None;
    }
    Some(Url { secure, host, port, path })
}

/// Строка адреса на стеке — то, во что складывается `Location`.
pub struct Location {
    buffer: [u8; MAX_URL],
    len: usize,
}

impl Default for Location {
    fn default() -> Self {
        Self::new()
    }
}

impl Location {
    #[must_use]
    pub const fn new() -> Self {
        Self { buffer: [0; MAX_URL], len: 0 }
    }

    pub fn set(&mut self, text: &str) -> bool {
        if text.len() > self.buffer.len() {
            return false;
        }
        self.buffer[..text.len()].copy_from_slice(text.as_bytes());
        self.len = text.len();
        true
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        // SAFETY: в буфер попадают только байты из `&str`, то есть UTF-8.
        unsafe { core::str::from_utf8_unchecked(&self.buffer[..self.len]) }
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// То, что нужно, чтобы поговорить по HTTPS.
///
/// Буферы приходят снаружи, из статика программы: их почти шестьдесят
/// килобайт, а стека у программы шестьдесят четыре.
pub struct Trust<'a> {
    pub buffers: &'a mut tls::Buffers,
    pub roots: x509::Store<'a>,
    /// Секунды эпохи Unix; ноль — «часы неизвестны, сроки не проверять».
    pub now: i64,
}

/// Рабочие буферы загрузки.
///
/// Их два, и это не расточительность. При HTTPS в первом лежат байты **с
/// провода** (шифрованные), а во втором — расшифрованное: пока первый
/// скармливается TLS, второй наполняется, и одним буфером тут не обойтись.
/// При обычном HTTP первый не используется вовсе.
pub struct Buffers<'a> {
    pub wire: &'a mut [u8],
    pub body: &'a mut [u8],
}

/// Забрать файл по адресу и отдать тело кусками.
///
/// `sink` возвращает `false`, если принять кусок не удалось, — тогда загрузка
/// прекращается с [`Error::SinkFailed`]. Так сюда попадает единственная
/// настоящая ошибка потребителя: на разделе состояния кончилось место.
pub fn get(
    url: &str,
    trust: Option<&mut Trust<'_>>,
    io: &mut Buffers<'_>,
    sink: &mut impl FnMut(&[u8]) -> bool,
) -> Result<Response, Error> {
    get_from(url, 0, 0, trust, io, sink)
}

/// То же, но с байта `start` (14.12, докачка): `Range: bytes=start-`.
///
/// При `start > 0` годится только `206` с `Content-Range`, начинающимся с
/// `start`; `total` (если не ноль) — каким обязан быть весь файл. Ответ `200`
/// — [`Error::RangeIgnored`], и тело тогда **не** отдаётся в `sink`: вызывающий
/// сам решит, начинать ли с нуля. Диапазон уходит и по всем переадресациям
/// (GitHub -> хранилище ассетов, оно `Range` понимает).
pub fn get_from(
    url: &str,
    start: u64,
    total: u64,
    trust: Option<&mut Trust<'_>>,
    io: &mut Buffers<'_>,
    sink: &mut impl FnMut(&[u8]) -> bool,
) -> Result<Response, Error> {
    let range = Range { start, total };
    let mut current = Location::new();
    if !current.set(url) {
        return Err(Error::BadUrl);
    }
    let mut trust = trust;
    let mut was_secure = false;

    for _ in 0..=MAX_REDIRECTS {
        let parsed = parse_url(current.as_str()).ok_or(Error::BadUrl)?;
        // Понижение канала — единственный переход, который мы запрещаем.
        if was_secure && !parsed.secure {
            return Err(Error::Downgrade);
        }
        was_secure = parsed.secure;

        let address = match parse_ip(parsed.host) {
            Some(address) => address,
            None => resolve(parsed.host).ok_or(Error::NoAddress)?,
        };

        let mut next = Location::new();
        let outcome = if parsed.secure {
            match trust.as_mut() {
                Some(trust) => once(parsed, address, Some(&mut **trust), range, io, sink, &mut next)?,
                None => return Err(Error::NoTrust),
            }
        } else {
            once(parsed, address, None, range, io, sink, &mut next)?
        };
        match outcome {
            Some(response) => return Ok(response),
            None => {
                if next.is_empty() {
                    return Err(Error::NoLocation);
                }
                current = next;
            }
        }
    }
    Err(Error::TooManyRedirects)
}

/// Одна попытка: соединиться, спросить, прочитать.
///
/// Возвращает `Ok(Some(..))` — ответ получен; `Ok(None)` — сервер переадресует,
/// и новый адрес записан в `next`.
fn once(
    url: Url<'_>,
    address: u32,
    trust: Option<&mut Trust<'_>>,
    range: Range,
    io: &mut Buffers<'_>,
    sink: &mut impl FnMut(&[u8]) -> bool,
    next: &mut Location,
) -> Result<Option<Response>, Error> {
    let socket = Socket::open()?;
    let result = exchange(&socket, url, address, trust, range, io, sink, next);
    socket.close();
    result
}

/// Соединение TCP — сокет-дескриптор (фаза 65e).
///
/// До 65e клиент сидел на старых сокетах, которые нельзя ждать: пустой сокет
/// означал `sleep_ms(2)` и новый вопрос, и каждое такое «пока нечего» стоило
/// тика планировщика, а на загрузке их тысячи. Дескриптор ждётся `SYS_POLL`, и
/// ядро будит ждущего по событию сети (фаза 65a) — сразу, как пришёл сегмент.
///
/// Сокет неблокирующий: чтение и запись не ждут сами, ждёт [`Socket::wait`].
/// Так у каждого ожидания остаётся свой срок и свои слова для его исхода.
struct Socket {
    fd: i64,
}

impl Socket {
    fn open() -> Result<Self, Error> {
        let fd = sockfd(true, true);
        if fd < 0 {
            return Err(Error::NoSocket);
        }
        Ok(Self { fd })
    }

    /// Соединиться и дождаться ответа собеседника.
    fn connect(&self, address: u32, port: u16) -> Result<(), Error> {
        let packed = ((address as usize) << 16) | usize::from(port);
        let started = sockctl(self.fd, SOCKCTL_CONNECT, packed);
        if started < 0 && started != ERR_IN_PROGRESS {
            return Err(Error::NoAnswer);
        }
        let deadline = uptime_ms() + CONNECT_TIMEOUT_MS;
        loop {
            let info = self.info().ok_or(Error::NoAnswer)?;
            if info.reset != 0 {
                return Err(Error::NoAnswer);
            }
            if info.open != 0 {
                return Ok(());
            }
            let now = uptime_ms();
            if now >= deadline {
                return Err(Error::NoAnswer);
            }
            self.wait(POLL_OUT, deadline - now);
        }
    }

    /// Забрать, что есть. Ноль — в сокете пусто **или** поток кончился;
    /// различает их [`Socket::ended`].
    fn recv(&self, buffer: &mut [u8]) -> usize {
        read(self.fd, buffer).max(0) as usize
    }

    /// Отдать всё, дожидаясь места в очереди отправки.
    fn send_all(&self, mut data: &[u8]) -> Result<(), Error> {
        let deadline = uptime_ms() + SEND_TIMEOUT_MS;
        while !data.is_empty() {
            let wrote = write(self.fd, data);
            if wrote > 0 {
                data = &data[wrote as usize..];
                continue;
            }
            if wrote != ERR_AGAIN {
                return Err(Error::Reset);
            }
            let now = uptime_ms();
            if now >= deadline {
                return Err(Error::Timeout);
            }
            self.wait(POLL_OUT, deadline - now);
        }
        Ok(())
    }

    /// Подождать готовности, но не дольше `limit_ms` и не дольше
    /// [`WAIT_SLICE_MS`]. Что именно случилось, вызывающий спросит сам.
    fn wait(&self, wanted: u32, limit_ms: u64) {
        let mut entry = [PollFd { fd: self.fd, wanted, ready: 0 }];
        poll(&mut entry, limit_ms.clamp(1, WAIT_SLICE_MS) as i64);
    }

    fn info(&self) -> Option<SockInfo> {
        let mut out = SockInfo::default();
        (sock_info(self.fd, &mut out) == 0).then_some(out)
    }

    /// Оборвано — или собеседник закрыл свою половину.
    fn ended(&self) -> bool {
        self.info().is_none_or(|info| info.reset != 0 || info.peer_closed != 0)
    }

    fn shutdown(&self) {
        sockctl(self.fd, SOCKCTL_SHUTDOWN, 0);
    }

    fn close(self) {
        close(self.fd);
    }
}

/// С какого байта просить файл и каким он обязан быть целиком.
#[derive(Clone, Copy)]
struct Range {
    start: u64,
    total: u64,
}

/// Десятичная запись числа в буфер вызывающего.
fn decimal(mut value: u64, out: &mut [u8; 20]) -> &str {
    let mut at = out.len();
    loop {
        at -= 1;
        out[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    // SAFETY: only ASCII digits were written.
    unsafe { core::str::from_utf8_unchecked(&out[at..]) }
}

/// `bytes S-E/T` -> (S, E, T).
fn content_range(value: &str) -> Option<(u64, u64, u64)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (span, total) = rest.split_once('/')?;
    let (first, last) = span.split_once('-')?;
    Some((first.trim().parse().ok()?, last.trim().parse().ok()?, total.trim().parse().ok()?))
}

#[allow(clippy::too_many_arguments)]
fn exchange(
    socket: &Socket,
    url: Url<'_>,
    address: u32,
    trust: Option<&mut Trust<'_>>,
    range: Range,
    io: &mut Buffers<'_>,
    sink: &mut impl FnMut(&[u8]) -> bool,
    next: &mut Location,
) -> Result<Option<Response>, Error> {
    socket.connect(address, url.port)?;

    let mut session = match trust {
        Some(trust) => {
            let mut seed = [0u8; 96];
            if !random(&mut seed) {
                return Err(Error::NoRandom);
            }
            let session =
                tls::Session::new(&mut *trust.buffers, trust.roots, url.host, trust.now, &seed)
                    .map_err(Error::Tls)?;
            Some(session)
        }
        None => None,
    };
    let mut wire = Wire { socket, session: session.as_mut() };
    wire.handshake(io.wire)?;

    // Запрос уходит кусками, а не собирается в буфер: собирать его пришлось бы
    // форматированием, которого у программы без кучи нет. По обычному HTTP их
    // всё равно склеит TCP; по TLS каждый кусок стал бы отдельной записью с
    // двадцатью байтами накладных, поэтому там запрос собирается в одну.
    let mut digits = [0u8; 20];
    let (range_head, range_value, range_tail) = if range.start > 0 {
        ("Range: bytes=", decimal(range.start, &mut digits), "-\r\n")
    } else {
        ("", "", "")
    };
    let parts = [
        "GET ",
        url.path,
        " HTTP/1.1\r\nHost: ",
        url.host,
        "\r\nUser-Agent: FossAi-sysupdate/1\r\nAccept: */*\r\n",
        range_head,
        range_value,
        range_tail,
        "Connection: close\r\n\r\n",
    ];
    wire.request(&parts, io.wire)?;
    // Сказать «я всё» нельзя: половина закрывается вместе с возможностью
    // получить ответ у собеседников, читающих до `FIN`. HTTP этого и не требует
    // — конец запроса виден по пустой строке.

    let mut header = alloc::vec![0u8; MAX_HEADER];
    let (body_start, filled) = read_header(&mut wire, io, &mut header)?;
    // Разбирает крейт `http` — тот же самый, которым читает запросы наш сервер
    // и который фаззится на хосте. Своего разбора здесь больше нет намеренно:
    // два разбора одного формата расходятся молча, а расходиться им тут есть
    // где — в том, где кончается голова и как посчитана длина тела.
    let answer = http::Response::parse(&header[..body_start]).map_err(|_| Error::NotHttp)?;
    let status = answer.status;

    if is_redirect(status) {
        let target = answer.head.value("location").ok_or(Error::NoLocation)?;
        // Относительный адрес (`/other/path`) достраивается до полного: сервер
        // вправе его прислать, и отказ выглядел бы как «файл не качается».
        if target.starts_with('/') {
            let mut full = Location::new();
            let scheme = if url.secure { "https://" } else { "http://" };
            if !push_all(&mut full, &[scheme, url.host, target]) {
                return Err(Error::BadUrl);
            }
            *next = full;
        } else if !next.set(target) {
            return Err(Error::BadUrl);
        }
        return Ok(None);
    }
    let mut expected = None;
    if range.start > 0 {
        match status {
            // The whole file instead of its tail: nothing goes to the sink.
            200 => return Err(Error::RangeIgnored),
            206 => {
                let (first, last, whole) =
                    answer.head.value("content-range").and_then(content_range).ok_or(Error::BadRange)?;
                if first != range.start || last.checked_add(1) != Some(whole) || (range.total != 0 && whole != range.total) {
                    return Err(Error::BadRange);
                }
                expected = Some(whole - first);
            }
            _ => return Err(Error::Status(status)),
        }
    } else if status != 200 {
        return Err(Error::Status(status));
    }
    let length = match answer.body(http::Method::Get) {
        Ok(http::Body::Length(length)) => length,
        Ok(http::Body::Chunked) => return Err(Error::Chunked),
        // Ни длины, ни кусков: тело кончится закрытием. Этот клиент так не
        // качает — без длины неизвестно, дошло ли всё, а именно это ему и надо
        // знать: следом идёт проверка подписи.
        Ok(_) => return Err(Error::NoLength),
        Err(_) => return Err(Error::NotHttp),
    };
    if expected.is_some_and(|expected| expected != length) {
        return Err(Error::BadRange);
    }

    // Хвост, приехавший вместе с заголовком, — это уже тело. Потерять его —
    // классическая ошибка такого разбора: файл оказывается короче ровно на то,
    // что поместилось в первый сегмент.
    let mut done = 0u64;
    if filled > body_start {
        let chunk = &header[body_start..filled];
        if chunk.len() as u64 > length {
            return Err(Error::Long);
        }
        if !sink(chunk) {
            return Err(Error::SinkFailed);
        }
        done += chunk.len() as u64;
    }

    let mut quiet_since = uptime_ms();
    while done < length {
        let read = wire.read(io.wire, io.body)?;
        if read > 0 {
            let chunk = &io.body[..read];
            if done + chunk.len() as u64 > length {
                return Err(Error::Long);
            }
            if !sink(chunk) {
                return Err(Error::SinkFailed);
            }
            done += chunk.len() as u64;
            quiet_since = uptime_ms();
            continue;
        }
        if wire.finished() {
            return Err(Error::Short { got: done, want: length });
        }
        let quiet = uptime_ms().saturating_sub(quiet_since);
        if quiet > BODY_STALL_MS {
            return Err(Error::Timeout);
        }
        socket.wait(POLL_IN, BODY_STALL_MS - quiet);
    }

    // Своя половина закрывается в конце: сервер уже сказал всё, что собирался, и
    // `FIN` от нас — это единственный способ дать ему закрыть соединение, не
    // дожидаясь своего таймаута.
    wire.close();
    socket.shutdown();
    Ok(Some(Response { status, length: done }))
}

/// Провод: сокет и, если разговор защищённый, сеанс TLS поверх него.
struct Wire<'a, 'b, 's> {
    socket: &'s Socket,
    session: Option<&'a mut tls::Session<'b>>,
}

impl Wire<'_, '_, '_> {
    /// Довести рукопожатие до конца. Для обычного HTTP не делает ничего.
    fn handshake(&mut self, scratch: &mut [u8]) -> Result<(), Error> {
        if self.session.is_none() {
            return Ok(());
        }
        let deadline = uptime_ms() + HANDSHAKE_TIMEOUT_MS;
        loop {
            self.flush()?;
            if self.session.as_ref().is_some_and(|session| session.ready()) {
                return Ok(());
            }
            let cap = {
                let session = self.session.as_ref().expect("проверено выше");
                scratch.len().min(session.room())
            };
            let read = self.socket.recv(&mut scratch[..cap]);
            if read > 0 {
                let session = self.session.as_mut().expect("проверено выше");
                let mut at = 0usize;
                while at < read {
                    let used = session.feed(&scratch[at..read]).map_err(Error::Tls)?;
                    if used == 0 {
                        break;
                    }
                    at += used;
                }
                continue;
            }
            if self.socket.ended() {
                return Err(Error::Reset);
            }
            let now = uptime_ms();
            if now > deadline {
                return Err(Error::Timeout);
            }
            self.socket.wait(POLL_IN, deadline - now);
        }
    }

    /// Отправить запрос: по TLS — одной записью, по HTTP — как есть.
    fn request(&mut self, parts: &[&str], scratch: &mut [u8]) -> Result<(), Error> {
        match self.session {
            None => {
                for part in parts {
                    self.write_socket(part.as_bytes())?;
                }
                Ok(())
            }
            Some(_) => {
                let mut at = 0usize;
                for part in parts {
                    if at + part.len() > scratch.len() {
                        return Err(Error::BadUrl);
                    }
                    scratch[at..at + part.len()].copy_from_slice(part.as_bytes());
                    at += part.len();
                }
                let session = self.session.as_mut().expect("проверено выше");
                session.send(&scratch[..at]).map_err(Error::Tls)?;
                self.flush()
            }
        }
    }

    /// Вытолкнуть в сокет всё, что TLS поставил в очередь.
    fn flush(&mut self) -> Result<(), Error> {
        let Some(session) = self.session.as_mut() else {
            return Ok(());
        };
        let pending = session.outgoing().len();
        if pending > 0 {
            self.socket.send_all(session.outgoing())?;
            session.consume_outgoing(pending);
        }
        Ok(())
    }

    /// Прочитать сколько-нибудь содержимого в `out`.
    ///
    /// Ноль означает ровно одно: **в сокете пусто**. Различие принципиальное и
    /// стоило отладочного дня. Запись TLS приезжает несколькими сегментами, и
    /// первый ответ «пока нечего» на полуприехавшей записи вызывающий читает
    /// как «данных больше не будет» — а собеседник к этому моменту уже прислал
    /// `FIN`, потому что отдал всё. Загрузка обрывается на «ответ кончился
    /// раньше времени» посреди исправного файла.
    ///
    /// Поэтому здесь цикл: из сокета вычитывается всё, пока не появится
    /// расшифрованное или пока сокет не опустеет.
    fn read(&mut self, scratch: &mut [u8], out: &mut [u8]) -> Result<usize, Error> {
        if self.session.is_none() {
            return Ok(self.socket.recv(out));
        }
        loop {
            let session = self.session.as_mut().expect("проверено выше");
            // Сначала — разобрать то, что уже лежит в приёмнике, и только потом
            // идти в сокет. Порядок именно этот, и он стоил отладочного дня:
            // последняя запись ответа приезжает, когда расшифрованное ещё не
            // забрано, и остаётся в приёмнике неразобранной. Сокет к этому
            // времени пуст, собеседник закрылся — и «ничего не пришло»
            // читается как «файл кончился». Не хватало ровно последней записи:
            // «приехало 524186 из 524288».
            //
            // Ровно та же ошибка, что и на другом конце этого разговора, в
            // HTTPS-сервере стенда: сначала разобрать прочитанное, потом читать.
            session.feed(&[]).map_err(Error::Tls)?;
            // Расшифрованное отдаётся раньше нового чтения: пока оно не забрано,
            // разбирать новые записи некуда.
            let ready = session.plaintext().len();
            if ready > 0 {
                let take = ready.min(out.len());
                out[..take].copy_from_slice(&session.plaintext()[..take]);
                session.consume_plaintext(take);
                return Ok(take);
            }
            // Больше, чем приёмник готов взять, читать нельзя: остаток пришлось
            // бы где-то держать, а держать его негде.
            let cap = scratch.len().min(session.room());
            let read = self.socket.recv(&mut scratch[..cap]);
            if read == 0 {
                return Ok(0);
            }
            let mut at = 0usize;
            while at < read {
                let used = session.feed(&scratch[at..read]).map_err(Error::Tls)?;
                if used == 0 {
                    break;
                }
                at += used;
            }
            // Ответ на `KeyUpdate` мог встать в очередь на отправку.
            self.flush()?;
        }
    }

    /// Данных больше не будет: собеседник закрылся.
    fn finished(&self) -> bool {
        if let Some(session) = self.session.as_ref() {
            if session.closed() && session.plaintext().is_empty() {
                return true;
            }
        }
        // Закрытая половина при непустой очереди означает «дочитай то, что
        // уже пришло», а не «данных больше не будет», — но здесь мы уже
        // спросили и не получили ничего.
        self.socket.ended()
    }

    fn close(&mut self) {
        if let Some(session) = self.session.as_mut() {
            session.close();
        }
        let _ = self.flush();
    }

    /// Отправить всё. «Места нет слишком долго» отделено от «оборвалось»
    /// намеренно: с этими двумя сообщениями человеку идти в разные стороны.
    fn write_socket(&mut self, data: &[u8]) -> Result<(), Error> {
        self.socket.send_all(data)
    }
}

/// Прочитать заголовок целиком и вернуть его длину и место, где начинается тело.
///
/// Тело почти всегда начинается **в том же буфере**: сервер отдаёт заголовок и
/// первые килобайты файла одним сегментом.
fn read_header(
    wire: &mut Wire<'_, '_, '_>,
    io: &mut Buffers<'_>,
    header: &mut [u8],
) -> Result<(usize, usize), Error> {
    let deadline = uptime_ms() + HEADER_TIMEOUT_MS;
    let mut filled = 0usize;
    loop {
        // Границу сообщения считает крейт `http`, и только он: считать её здесь
        // своим способом значило бы завести второе мнение о том, где кончается
        // голова, — то самое, на котором расходятся прокси.
        if let Some(body) = http::head_end(&header[..filled]) {
            return Ok((body, filled));
        }
        if filled == header.len() {
            return Err(Error::HugeHeader);
        }
        let read = wire.read(io.wire, &mut header[filled..])?;
        if read > 0 {
            filled += read;
            continue;
        }
        // Собеседник закрылся, не дописав заголовка: это не «ответ кончился», а
        // «ответа не было».
        if wire.finished() {
            return Err(Error::NotHttp);
        }
        let now = uptime_ms();
        if now > deadline {
            return Err(Error::Timeout);
        }
        wire.socket.wait(POLL_IN, deadline - now);
    }
}

/// Код, который означает «файл в другом месте».
///
/// `303` в этом списке потому, что сервер вправе ответить им и на `GET`; `307`
/// и `308` — потому, что ими GitHub переадресует на CDN.
const fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

/// Send `body` with `POST` and read the answer (29.11, `/bin/bugreport`).
///
/// No redirects: a report that the server sends elsewhere is not followed (a
/// POST repeated to an address the server chose is not what was agreed to),
/// and `https` without `trust` is refused as in [`get`]. Any status comes back
/// as `Ok` - `201`, `429` and `413` mean different things to the caller. The
/// answer body is copied into `answer` up to its length; `Response::length` is
/// how much was copied.
pub fn post(
    url: &str,
    content_type: &str,
    body: &[u8],
    trust: Option<&mut Trust<'_>>,
    io: &mut Buffers<'_>,
    answer: &mut [u8],
) -> Result<Response, Error> {
    let parsed = parse_url(url).ok_or(Error::BadUrl)?;
    let address = match parse_ip(parsed.host) {
        Some(address) => address,
        None => resolve(parsed.host).ok_or(Error::NoAddress)?,
    };
    let trust = match (parsed.secure, trust) {
        (true, None) => return Err(Error::NoTrust),
        (true, trust) => trust,
        (false, _) => None,
    };
    let socket = Socket::open()?;
    let result = post_exchange(&socket, parsed, address, trust, content_type, body, io, answer);
    socket.close();
    result
}

#[allow(clippy::too_many_arguments)]
fn post_exchange(
    socket: &Socket,
    url: Url<'_>,
    address: u32,
    trust: Option<&mut Trust<'_>>,
    content_type: &str,
    body: &[u8],
    io: &mut Buffers<'_>,
    answer: &mut [u8],
) -> Result<Response, Error> {
    socket.connect(address, url.port)?;
    let mut session = match trust {
        Some(trust) => {
            let mut seed = [0u8; 96];
            if !random(&mut seed) {
                return Err(Error::NoRandom);
            }
            Some(
                tls::Session::new(&mut *trust.buffers, trust.roots, url.host, trust.now, &seed)
                    .map_err(Error::Tls)?,
            )
        }
        None => None,
    };
    let mut wire = Wire { socket, session: session.as_mut() };
    wire.handshake(io.wire)?;

    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut length = body.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (length % 10) as u8;
        length /= 10;
        if length == 0 {
            break;
        }
    }
    // SAFETY: only ASCII digits were written.
    let length_text = unsafe { core::str::from_utf8_unchecked(&digits[at..]) };
    let parts = [
        "POST ",
        url.path,
        " HTTP/1.1\r\nHost: ",
        url.host,
        "\r\nUser-Agent: FossAi-bugreport/1\r\nAccept: application/json\r\nConnection: close\r\nContent-Type: ",
        content_type,
        "\r\nContent-Length: ",
        length_text,
        "\r\n\r\n",
    ];
    wire.request(&parts, io.wire)?;
    // The body in pieces: by TLS each piece is one record, which must fit
    // the session's outgoing buffer; plain HTTP takes it whole.
    match wire.session.as_mut() {
        None => wire.write_socket(body)?,
        Some(_) => {
            for piece in body.chunks(4096) {
                let session = wire.session.as_mut().expect("checked above");
                session.send(piece).map_err(Error::Tls)?;
                wire.flush()?;
            }
        }
    }

    let mut header = alloc::vec![0u8; MAX_HEADER];
    let (body_start, filled) = read_header(&mut wire, io, &mut header)?;
    let parsed = http::Response::parse(&header[..body_start]).map_err(|_| Error::NotHttp)?;
    let status = parsed.status;
    let want = match parsed.body(http::Method::Other) {
        Ok(http::Body::Length(length)) => Some(length),
        _ => None,
    };
    let mut copied = 0usize;
    let cap = answer.len();
    let mut take = |chunk: &[u8], copied: &mut usize| {
        let room = cap - *copied;
        let n = chunk.len().min(room);
        answer[*copied..*copied + n].copy_from_slice(&chunk[..n]);
        *copied += n;
    };
    let mut done = (filled - body_start) as u64;
    take(&header[body_start..filled], &mut copied);
    let mut quiet_since = uptime_ms();
    while want.is_none_or(|want| done < want) && copied < cap {
        let read = wire.read(io.wire, io.body)?;
        if read > 0 {
            take(&io.body[..read], &mut copied);
            done += read as u64;
            quiet_since = uptime_ms();
            continue;
        }
        if wire.finished() {
            break;
        }
        let quiet = uptime_ms().saturating_sub(quiet_since);
        if quiet > BODY_STALL_MS {
            break;
        }
        socket.wait(POLL_IN, BODY_STALL_MS - quiet);
    }
    wire.close();
    socket.shutdown();
    Ok(Response { status, length: copied as u64 })
}

/// Сложить строку из кусков; `false`, если не поместилось.
fn push_all(out: &mut Location, parts: &[&str]) -> bool {
    let total: usize = parts.iter().map(|part| part.len()).sum();
    if total > out.buffer.len() {
        return false;
    }
    out.len = 0;
    for part in parts {
        out.buffer[out.len..out.len + part.len()].copy_from_slice(part.as_bytes());
        out.len += part.len();
    }
    true
}

/// Разобрать адрес вида `10.0.2.2`.
#[must_use]
pub fn parse_ip(text: &str) -> Option<u32> {
    let mut bytes = [0u8; 4];
    let mut seen = 0;
    for (index, part) in text.split('.').enumerate() {
        if index >= 4 {
            return None;
        }
        bytes[index] = part.parse::<u8>().ok()?;
        seen = index + 1;
    }
    (seen == 4).then(|| u32::from_be_bytes(bytes))
}
