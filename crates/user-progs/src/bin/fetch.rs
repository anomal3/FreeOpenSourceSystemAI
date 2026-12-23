//! `fetch` — забрать файл по адресу.
//!
//! ```text
//!   fetch <адрес>            напечатать содержимое
//!   fetch <адрес> <файл>     записать в файл
//!   fetch <адрес> -          сосчитать байты и выбросить их
//!   fetch --ca <файл> ...    доверять корням из этого файла (а не /etc/ca.pem)
//!   fetch --sha256 ...       посчитать SHA-256 по дороге, как sysupdate
//! ```
//!
//! В конце печатается средняя скорость (`fetch: average N KiB/s`) — по ней
//! сценарий `update-speed` (22.12) меряет сеть, TLS, хеш и запись на диск по
//! отдельности.
//!
//! Третья форма нужна ровно затем, зачем и вся программа: спросить «достаёт ли
//! эта машина до того сервера и с какой скоростью», не занимая места на диске и
//! не заливая экран содержимым.
//!
//! # Зачем она есть
//!
//! Затем, что до фазы 39a единственным, кто ходил в сеть за файлом, был
//! `sysupdate`, и проверить сеть отдельно от обновления было нечем. Теперь
//! HTTPS есть, и вопрос «а достаёт ли эта машина до того сервера» обязан иметь
//! ответ короче, чем «попробуйте обновиться».
//!
//! Заодно это единственное место, где человек видит работу TLS своими глазами:
//! адрес на `https://`, строка про проверенную цепочку и число байт.
//!
//! # Чему эта программа **не** доверяет
//!
//! Ничему, и это стоит сказать прямо. Она проверяет цепочку сертификатов — имя,
//! сроки, подписи, корень из `ca.pem`, — но проверенный канал не делает
//! содержимое годным. Файл, приехавший сюда, — это просто байты с чужой машины.
//! Всё, что система ставит себе, проверяется подписью Ed25519 отдельно и не
//! этой программой.

#![no_std]
#![no_main]

extern crate alloc;

use user_progs::{
    Args, FileWriter, Line, close, config_path, exit, http, open, print, println, read, time_now,
    uptime_ms,
};

/// Имя файла с доверенными корнями. Тот же, что читает `sysupdate`.
const CA: &str = "ca.pem";

/// Буфер под расшифрованное содержимое (по HTTP - прямо из сокета): 64 КиБ
/// с 22.12, было 8 - вызов на каждые восемь килобайт.
static mut BODY: [u8; 64 * 1024] = [0; 64 * 1024];

/// Буфер под байты с провода: запись TLS (до 16 КиБ) - одним вызовом.
static mut WIRE: [u8; 32 * 1024] = [0; 32 * 1024];

/// Буфер записи в файл (фаза 65f): на диск — кусками по 64 КиБ, целыми
/// блоками ext2, а не по сегменту сети.
static mut OUTPUT: [u8; 64 * 1024] = [0; 64 * 1024];

/// Буферы соединения TLS.
static mut TLS_IO: tls::Buffers = tls::Buffers::new();

/// Текст `ca.pem` и он же, разобранный в DER.
static mut CA_TEXT: [u8; 16 * 1024] = [0; 16 * 1024];
static mut CA_DER: [u8; 12 * 1024] = [0; 12 * 1024];

#[unsafe(no_mangle)]
pub extern "C" fn _start(argc: usize, argv: *const *const u8) -> ! {
    // SAFETY: пара (argc, argv) приходит от ядра, которое собрало её из
    // командной строки и держит живой всё время работы программы.
    let args = unsafe { Args::new(argc, argv) };
    let mut at = 1;
    let mut ca = None;
    let mut sha = false;
    let mut post = None;
    loop {
        match args.get(at) {
            Some("--ca") => {
                ca = args.get(at + 1);
                at += 2;
            }
            Some("--post") => {
                post = args.get(at + 1);
                at += 2;
            }
            Some("--sha256") => {
                sha = true;
                at += 1;
            }
            _ => break,
        }
    }
    let Some(url) = args.get(at) else {
        println("usage: fetch [--ca file] [--sha256] <url> [file|-]");
        println("       fetch [--ca file] --post <file> <url>");
        println("  '-' counts the bytes and throws them away");
        println("  http:// and https:// ; the roots come from /etc/ca.pem or --ca");
        println("  --sha256 hashes the body on the way, as sysupdate does");
        println("  --post sends the file as application/octet-stream and prints the answer");
        exit(2);
    };
    if let Some(file) = post {
        exit(send(url, file, ca));
    }
    exit(fetch(url, args.get(at + 1), ca, sha));
}

/// `--post` (23.12): the file whole, the way `ddk submit` and `bugreport`
/// send theirs.
fn send(url: &str, file: &str, ca: Option<&str>) -> i64 {
    let mut info = user_abi::Stat::default();
    let fd = open(file);
    if fd < 0 || user_progs::stat(file, &mut info) != 0 {
        Line::to_log().str("fetch: cannot read ").str(file).end();
        return 1;
    }
    let mut data = alloc::vec![0u8; info.size as usize];
    let mut got = 0;
    while got < data.len() {
        let step = read(fd, &mut data[got..]);
        if step <= 0 {
            break;
        }
        got += step as usize;
    }
    close(fd);
    let mut trust = roots(ca).map(|roots| {
        // SAFETY: the static belongs to this single-threaded program.
        let buffers = unsafe { &mut *core::ptr::addr_of_mut!(TLS_IO) };
        http::Trust { buffers, roots, now: time_now() as i64 }
    });
    // SAFETY: as above.
    let mut io = unsafe { http::Buffers { wire: &mut *core::ptr::addr_of_mut!(WIRE), body: &mut *core::ptr::addr_of_mut!(BODY) } };
    let mut answer = [0u8; 2048];
    match http::post(url, "application/octet-stream", &data[..got], trust.as_mut(), &mut io, &mut answer) {
        Ok(response) => {
            let length = (response.length as usize).min(answer.len());
            Line::new().str("fetch: sent ").num(got as u64).str(" bytes, status ").num(u64::from(response.status)).end();
            println(core::str::from_utf8(&answer[..length]).unwrap_or("<binary>"));
            i64::from(!(200..300).contains(&response.status))
        }
        Err(err) => {
            Line::to_log().str("fetch: ").str(err.text()).end();
            1
        }
    }
}

fn fetch(url: &str, target: Option<&str>, ca: Option<&str>, sha: bool) -> i64 {
    let mut trust = roots(ca).map(|roots| {
        // SAFETY: статик принадлежит этой задаче: программа однопоточная, а до
        // второй копии себя ей не дотянуться.
        let buffers = unsafe { &mut *core::ptr::addr_of_mut!(TLS_IO) };
        let now = time_now() as i64;
        if now == 0 {
            println("fetch: this system does not know the date; certificate dates unchecked");
        }
        http::Trust { buffers, roots, now }
    });
    if trust.is_none() && url.starts_with("https://") {
        println("fetch: no ca.pem in /etc nor in the image defaults; https is not available");
        return 1;
    }

    // Куда складывать: в файл или на экран. Файл открывается **до** первого
    // байта из сети, чтобы «некуда писать» выяснилось до загрузки, а не после.
    let fd = match target {
        // Чёрточка — «посчитать и выбросить». Отдельно от «печатать на экран»:
        // полмегабайта в серийную линию — это не проверка сети, а полчаса
        // вывода.
        Some("-") => None,
        Some(path) => {
            let fd = user_progs::open_write(path, true, true);
            if fd < 0 {
                Line::to_log().str("fetch: cannot write ").str(path).end();
                return 1;
            }
            Some(fd)
        }
        None => None,
    };

    let discard = target == Some("-");
    let started = uptime_ms();
    let mut total = 0u64;
    let mut failed = false;

    // SAFETY: статики принадлежат этой задаче, см. пояснение выше.
    let wire = unsafe { &mut *core::ptr::addr_of_mut!(WIRE) };
    // SAFETY: то же самое.
    let body = unsafe { &mut *core::ptr::addr_of_mut!(BODY) };
    let mut io = http::Buffers { wire, body };
    // SAFETY: то же самое.
    let mut output = fd.map(|fd| FileWriter::new(fd, unsafe { &mut *core::ptr::addr_of_mut!(OUTPUT) }));

    let mut hasher = sha.then(fpk::Hasher::new);
    let mut result = http::get(url, trust.as_mut(), &mut io, &mut |chunk: &[u8]| {
        total += chunk.len() as u64;
        if let Some(hasher) = hasher.as_mut() {
            hasher.update(chunk);
        }
        match output.as_mut() {
            Some(output) => {
                if !output.push(chunk) {
                    failed = true;
                    return false;
                }
            }
            // На экран отдаётся как есть: `fetch` без второго аргумента — это
            // «покажи, что там», и текст индекса читается глазами.
            None if !discard => {
                if let Ok(text) = core::str::from_utf8(chunk) {
                    print(text);
                } else {
                    print("<binary>");
                }
            }
            None => {}
        }
        true
    });

    // Хвост из буфера — до закрытия и до отчёта о скорости: запись на диск —
    // часть загрузки в файл.
    if let Some(output) = output.as_mut() {
        if result.is_ok() && !output.flush() {
            failed = true;
            result = Err(http::Error::SinkFailed);
        }
    }
    if let Some(fd) = fd {
        close(fd);
    }

    match result {
        Ok(_) => {
            let elapsed = uptime_ms().saturating_sub(started).max(1);
            Line::new()
                .str("fetch: ")
                .num(total)
                .str(" bytes in ")
                .num(elapsed)
                .str(" ms (")
                .num(total * 1000 / elapsed / 1024)
                .str(" KiB/s)")
                .end();
            if let Some(hasher) = hasher.take() {
                let digest = hasher.finish();
                let mut line = Line::new();
                line.str("fetch: sha256 ");
                for pair in digest.chunks(2) {
                    line.hex4(u16::from_be_bytes([pair[0], pair[1]]));
                }
                line.end();
            }
            // One number for the bench (`update-speed`): KiB/s, whole.
            Line::new().str("fetch: average ").num(total * 1000 / elapsed / 1024).str(" KiB/s").end();
            0
        }
        Err(err) => {
            if failed {
                println("fetch: writing failed; is there room left?");
            } else {
                let mut line = Line::to_log();
                line.str("fetch: ").str(err.text());
                // Число там, где оно есть: «ответ кончился раньше» без пары
                // «сколько приехало из скольких» отправляет искать обрыв связи,
                // а причина бывает совсем в другом.
                if let http::Error::Short { got, want } = err {
                    line.str(" (")
                        .signed(got as i64)
                        .str(" of ")
                        .signed(want as i64);
                    line.str(" bytes)");
                }
                if let http::Error::Status(code) = err {
                    line.str(" (").signed(i64::from(code)).str(")");
                }
                line.end();
            }
            1
        }
    }
}

/// Прочитать `ca.pem` и построить хранилище корней.
fn roots(ca: Option<&str>) -> Option<x509::Store<'static>> {
    let fd = match ca {
        Some(file) => open(file),
        None => open(config_path(CA)?.as_str()),
    };
    if fd < 0 {
        return None;
    }
    // SAFETY: статик принадлежит этой задаче, см. пояснение выше.
    let text_buffer = unsafe { &mut *core::ptr::addr_of_mut!(CA_TEXT) };
    let got = read(fd, text_buffer);
    close(fd);
    let text = core::str::from_utf8(&text_buffer[..got.max(0) as usize]).ok()?;
    // SAFETY: то же самое.
    let der = unsafe { &mut *core::ptr::addr_of_mut!(CA_DER) };
    match x509::Store::parse_pem(text, der) {
        Ok(store) if !store.is_empty() => Some(store),
        _ => None,
    }
}
