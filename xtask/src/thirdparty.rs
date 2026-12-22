//! Чужой проект, собранный нашим набором. Это и есть проверка фазы 46.
//!
//! # Почему проверка именно такая
//!
//! Набор, проверенный своими же программами, не проверен ничем: мы писали и
//! программы, и набор, и подгоняли одно под другое, не замечая этого. Настоящий
//! вопрос — «соберётся ли то, что писали не мы и не про нас», — и ответ на него
//! даёт только чужой исходник, взятый **без единой правки**.
//!
//! Отсюда все решения ниже:
//!
//! * **Исходники приносятся с их сервера и проверяются по хешу**, а не лежат в
//!   нашем дереве. Копия в репозитории — это копия, которую однажды кто-нибудь
//!   поправит «на одну строчку», и проверка перестанет что-либо значить.
//! * **`CC` не задаётся.** Задаётся `CHOST=x86_64-freeos` и путь к каталогу
//!   обёрток — дальше zlib находит `x86_64-freeos-gcc`, `-ar`, `-ranlib` сам, по
//!   своему же соглашению. Это то же самое, что делает любой настоящий
//!   кросс-набор, и проверяет оно не «умеет ли наш компилятор», а «выглядим ли
//!   мы как набор, который чужой проект узнаёт».
//! * **Дерево исходников для каждой архитектуры своё, а исходное не трогается
//!   вовсе.** Так видно, что правок не было: распакованное дерево остаётся
//!   ровно таким, каким приехало.
//!
//! # Что этой проверке нужно на хосте, кроме LLVM
//!
//! `make` и `sh`. Первый ставится (`winget install --id ezwinports.make`),
//! второй приезжает с Git. Обойтись без них было бы можно — собрать зlib своим
//! списком файлов, — но это ровно та подгонка, против которой написана вся
//! проверка: чужой проект собирается **своей** сборочной системой или не
//! собирается вовсе.
//!
//! И `gperf` (фаза 61b, `winget install --id oss-winget.gperf`): им fontconfig
//! порождает при сборке таблицу имён своих свойств. Без него `configure`
//! проходит (его проверка `gperf` пустой ответ принимает), а падает `make` —
//! на `fcobjshash.h`. Вход `gperf` пишет препроцессор цели в конвейере, и его
//! ошибка теряется: `gperf` жалуется на пустой файл, а пустой файл остаётся и
//! валит все следующие `make` в том же дереве.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};

use crate::arch::Arch;
use crate::{cbuild, sdk};

/// Куда складываются чужие исходники и их сборки.
fn dir() -> PathBuf {
    sdk::root().join("thirdparty")
}

/// Чем собирается чужой проект.
///
/// Вид, а не общий рецепт с флажками: у zlib есть свой `configure`, у Lua его
/// нет вовсе — и делать вид, что оба собираются одинаково, значило бы подгонять
/// их под нас. Каждый собирается **своим** способом, тем самым, что написан в
/// его собственной документации для кросс-сборки.
#[derive(Clone, Copy, PartialEq, Eq)]
enum How {
    /// `./configure` находит набор по `CHOST`, дальше `make` и `make install`.
    Configure,
    /// `make <платформа>` с указанным компилятором, дальше `make install`.
    ///
    /// Так кросс-собирают Lua: `configure` у него нет, платформа выбирается
    /// целью, а компилятор передаётся переменной — ровно это и написано в его
    /// `doc/readme.html`.
    MakePlatform(&'static str),
    /// Обычный GNU `configure`: `--host=<триплет>`, статическая сборка в
    /// sysroot и свои ключи проекта (фаза 61). Так собирается почти всё, что
    /// написано под autotools: инструменты с приставкой триплета, включая
    /// `pkg-config`, `configure` находит сам.
    Autotools(Autotools),
    /// Не сборка, а файлы: взять из архива и положить в набор одни на обе
    /// архитектуры (фаза 61, шрифт). Пары — путь в архиве и имя в
    /// [`cbuild::fonts_dir`].
    Files(&'static [(&'static str, &'static str)]),
    /// mbedTLS (фаза 65c): у него ни `configure`, ни установки под чужой
    /// префикс — `make -C library` с нашим компилятором, а свои настройки
    /// (`ports/mbedtls/freeos-config.h`) дописываются в копию его
    /// `mbedtls_config.h`, а случайность и часы (`ports/mbedtls/freeos.c`)
    /// вшиваются в `libmbedcrypto.a`. Так и велит его `README` для
    /// кросс-сборки: компилятор — переменной, настройки — файлом.
    MbedTls,
    /// SDL2 (фаза 68b): без `configure`, как SDL велит переносить себя на
    /// новую платформу (`docs/README-porting.md`): свои настройки
    /// (`SDL_config_freeos.h`), свои драйверы видео и звука и список
    /// исходников (`Makefile.freeos`) — всё из `ports/sdl2`. В самих
    /// исходниках SDL правка одна, `ports/sdl2/freeos.patch`: имя платформы и
    /// два драйвера в списках SDL.
    Sdl2,
    /// doomgeneric (фаза 68d): его собственный `Makefile.sdl` с нашим
    /// компилятором и SDL2 из набора; программа — `bin/doom` в sysroot.
    /// Звук doomgeneric берёт у SDL2_mixer (фаза 68e); без него из его списка
    /// объектов убираются три звуковых (`i_sdlsound`, `i_sdlmusic`,
    /// `mus2mid`), а без `FEATURE_SOUND` он собирает заглушки (`dummy.c`).
    Doomgeneric,
    /// Данные игр (фаза 68d): файлы из архива в [`cbuild::games_dir`] —
    /// пары «путь в архиве» и «имя там».
    Games(&'static [(&'static str, &'static str)]),
    /// Стандартная библиотека C++ (фаза 70d): libunwind, libc++abi и libc++
    /// из исходников LLVM той же версии, что clang набора, — их собственной
    /// сборкой «runtimes» на CMake, так, как LLVM собирает их для picolibc
    /// (`libcxx/cmake/caches/Armv7M-picolibc.cmake`), но с потоками, часами,
    /// файловой системой и локалями: у нас они есть. Из архива всего
    /// LLVM (160 МиБ) распаковывается только нужное ([`LLVM_MEMBERS`]).
    LlvmRuntimes,
    /// llama.cpp (фаза 70d): своим CMake с файлом набора
    /// ([`sdk::cmake_toolchain`]); программы из списка — в `bin/` sysroot.
    LlamaCpp(&'static [&'static str]),
    /// Модель для llama.cpp (фаза 70d): файл GGUF как есть, не архив, — в
    /// [`cbuild::games_dir`] под своим именем.
    Model,
    /// Корень программ Linux из пакетов Debian (фаза 71b): не один архив, а
    /// десяток `.deb` со своими хешами — см. [`crate::debian`].
    Debian,
    /// Chromium без окна из Debian 12 (фаза 71h): семь десятков `.deb` со
    /// своими хешами — см. [`crate::chromium`].
    Chromium,
    /// Java (JetBrains Runtime 25) из дистрибутива Rider для Linux — см.
    /// [`crate::java`].
    Java,
    /// GE-Proton (12.11) без Steam и свои зависимости — см. [`crate::proton`].
    Proton,
    /// OBS Studio из Debian 13 (23.11) и то, что он загружает, — см.
    /// [`crate::obs`].
    Obs,
    /// VLC 3.0 из Debian 13 (24.11): стандартный видеоплеер — см.
    /// [`crate::vlc`].
    Vlc,
    /// NetSurf (начато 03.11): браузер и десяток его библиотек одним архивом,
    /// каждая — своим `buildsystem`; поверхность окна и патчи — в
    /// `ports/netsurf`. См. [`crate::netsurf`].
    NetSurf,
    /// 7-Zip (24.11): своим `makefile.gcc` в своём каталоге (архив
    /// исходников плоский) — см. [`crate::sevenzip`].
    SevenZip,
    /// Rupor (24.11): the Linux client of Roman's messenger, Xwayland and
    /// WebKitGTK from Debian 13 - see [`crate::rupor`].
    Rupor,
    /// Node.js 24 LTS with npm, git, ripgrep and OpenSSH for AI coding agents
    /// (29.11) - see [`crate::nodejs`].
    Nodejs,
    /// The real .NET 10 (CoreCLR linux-x64, ASP.NET Core) and its SDK (21.12)
    /// - see [`crate::dotnet`].
    Dotnet,
}

/// Что распаковывать из архива LLVM для [`How::LlvmRuntimes`]: сборка
/// «runtimes», три библиотеки, общие модули CMake и llvm-libc — из неё
/// libc++ берёт разбор чисел с плавающей точкой (`from_chars`,
/// `libc/shared`). Тесты не нужны — их десятки тысяч файлов, а
/// `LLVM_INCLUDE_TESTS` выключен.
const LLVM_MEMBERS: [&str; 7] = ["runtimes", "libunwind", "libcxxabi", "libcxx", "libc", "cmake", "llvm/cmake"];

/// Свои ключи проекта, собираемого GNU `configure`.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Autotools {
    /// Ключи `configure` сверх общих; `{prefix}` заменяется на sysroot
    /// архитектуры, как и в [`Autotools::make`].
    configure: &'static [&'static str],
    /// Переменные `make` — и сборке, и установке. Обычно `SUBDIRS=<библиотека>`,
    /// чтобы не собирать тесты и примеры, которым нужно то, чего в системе нет
    /// (`fork`). `{prefix}` заменяется на sysroot архитектуры, `{triple}` —
    /// на триплет набора (фаза 68f: `AR={triple}-ar` проекту, чей
    /// `configure` архиватор не ищет).
    make: &'static [&'static str],
    /// Приставки аргументов, которые sh из Git не должен переписывать как пути
    /// (`MSYS2_ARG_CONV_EXCL`, через `;`). Пусто — переписывать как обычно.
    ///
    /// Путь цели, вшитый в библиотеку ключом `-DИМЯ="/etc/…"`, sh из Git Bash,
    /// запуская компилятор (программу Windows), молча превращает в
    /// «C:/Program Files/Git/etc/…» — путь своей установки. Собирается всё, а
    /// в системе библиотека ищет свои файлы там, где их нет (так было у Mono,
    /// фаза 60; fontconfig вшивает пути тем же способом).
    keep_paths: &'static str,
    /// Файлы установки, которые едут в образ, — одни на обе архитектуры: путь
    /// в sysroot и имя в [`cbuild::fonts_dir`]. Берутся из sysroot последней
    /// собранной архитектуры; пусто — ничего.
    shared: &'static [(&'static str, &'static str)],
}

impl Autotools {
    const fn plain(configure: &'static [&'static str], make: &'static [&'static str]) -> How {
        How::Autotools(Autotools { configure, make, keep_paths: "", shared: &[] })
    }
}

/// Чужой проект: как его зовут, откуда брать и чем проверить.
struct Project {
    name: &'static str,
    version: &'static str,
    url: &'static str,
    /// SHA-256 архива. Не удобство, а условие: исходник, приехавший по сети,
    /// проверяется до того, как его начнут собирать нашим компилятором.
    sha256: &'static str,
    /// Каталог, который появляется после распаковки.
    unpacked: &'static str,
    how: How,
    /// Что обязано появиться в наборе после установки. Пусто — не проверять.
    ///
    /// Проверка не формальность: `make install`, не нашедший чего-нибудь,
    /// охотно заканчивается успехом, и тогда «проект собран» значит «проект
    /// собран неизвестно куда».
    installs: &'static [&'static str],
}

/// Чем проверяется набор.
///
/// zlib выбран не за размер, а за устройство: свой рукописный `configure`, своя
/// проверка компилятора, `Makefile`, работа с файлами и с памятью, и никакой
/// зависимости от Linux. Ровно тот класс проекта, ради которого набор и
/// существует.
const PROJECTS: [Project; 31] = [
    Project {
        name: "zlib",
        version: "1.3.1",
        url: "https://github.com/madler/zlib/releases/download/v1.3.1/zlib-1.3.1.tar.gz",
        sha256: "9a93b2b7dfdac77ceba5a558a580e74667dd6fede4585b91eefb60f03b72df23",
        unpacked: "zlib-1.3.1",
        how: How::Configure,
        installs: &["lib/libz.a", "include/zlib.h"],
    },
    // Lua — второй чужой проект и первый, который едет в систему **программой**,
    // а не библиотекой. Выбран он не за размер: это законченное приложение на
    // чистом C89 без единой строки под конкретную систему, со своим сборщиком
    // байткода, своей виртуальной машиной и своим сборщиком мусора. Из системных
    // услуг ему нужно ровно то, чего у нас до сих пор не было: `rename` и
    // `system` (см. `libc/freeos/syscalls.c`).
    //
    // Хеш — тот, что опубликован на lua.org рядом с архивом, а не тот, что
    // приехал: сверять скачанное с ним же значит не сверять ничего.
    Project {
        name: "lua",
        version: "5.4.9",
        url: "https://www.lua.org/ftp/lua-5.4.9.tar.gz",
        sha256: "2335b6c582a52654f94612bf10d2f4672805d05329aa6568b1d8cd9e5c6fb8e6",
        unpacked: "lua-5.4.9",
        // `generic` — сборка без единого предположения о системе: ни POSIX, ни
        // Linux, ни readline. Ровно то, чем мы являемся.
        how: How::MakePlatform("generic"),
        installs: &["bin/lua", "lib/liblua.a", "include/lua.h"],
    },
    // Фаза 61 — рисование для `System.Drawing` Mono: libgdiplus стоит на cairo,
    // cairo — на pixman (растеризация), libpng (PNG, поверх zlib) и freetype
    // (шрифты). Порядок в списке — порядок зависимостей. Хеши — опубликованные
    // рядом с архивами.
    Project {
        name: "libpng",
        version: "1.6.43",
        url: "https://download.sourceforge.net/libpng/libpng-1.6.43.tar.xz",
        sha256: "6a5ca0652392a2d7c9db2ae5b40210843c0bbc081cbd410825ab00cc59f14a6c",
        unpacked: "libpng-1.6.43",
        // Утилиты `pngfix` и соседи — программы для машины, которой у нас нет
        // в `/bin`; библиотеке они не нужны.
        how: Autotools::plain(&["--disable-tools"], &[]),
        installs: &["lib/libpng16.a", "include/png.h", "lib/pkgconfig/libpng.pc"],
    },
    Project {
        name: "pixman",
        version: "0.42.2",
        url: "https://cairographics.org/releases/pixman-0.42.2.tar.gz",
        sha256: "ea1480efada2fd948bc75366f7c349e1c96d3297d09a3fe62626e38e234a625e",
        unpacked: "pixman-0.42.2",
        // Последняя версия с autotools (дальше — только meson). GTK и libpng
        // нужны лишь её тестам.
        // Тесты — `fork` и `waitpid`, которых нет; собирается только сама
        // библиотека.
        how: Autotools::plain(&["--disable-gtk", "--disable-libpng", "--disable-openmp"], &["SUBDIRS=pixman"]),
        installs: &["lib/libpixman-1.a", "include/pixman-1/pixman.h", "lib/pkgconfig/pixman-1.pc"],
    },
    Project {
        name: "freetype",
        version: "2.13.2",
        url: "https://download.savannah.gnu.org/releases/freetype/freetype-2.13.2.tar.xz",
        sha256: "12991c4e55c506dd7f9b765933e62fd2be2e06d421505d7950a132e4f1bb484d",
        unpacked: "freetype-2.13.2",
        // Сжатые шрифты — через zlib, PNG-глифы — через libpng; HarfBuzz,
        // Brotli и bzip2 не нужны.
        how: Autotools::plain(&[
            "--with-zlib=yes",
            "--with-png=yes",
            "--with-harfbuzz=no",
            "--with-brotli=no",
            "--with-bzip2=no",
            // Компилятор машины сборки: им freetype собирает свою утилиту
            // `apinames`, которая исполняется здесь же, при сборке. clang от
            // LLVM на Windows сам находит MSVC и собирает под хост.
            "CC_BUILD=clang",
        ], &[
            // Свой Makefile freetype делает путь к себе абсолютным через `pwd`,
            // а `pwd` у sh из Git — это `/e/…`, которого `make` для Windows не
            // понимает. Переменная командной строки сильнее присваивания в
            // Makefile: путь остаётся относительным, а собирается она из корня.
            "TOP_DIR=.",
        ]),
        installs: &["lib/libfreetype.a", "include/freetype2/ft2build.h", "lib/pkgconfig/freetype2.pc"],
    },
    // Фаза 61b — выбор шрифта по имени. libgdiplus ищет шрифты только через
    // fontconfig («Arial» → лучший из того, что есть), а fontconfig читает
    // свои настройки XML-разборщиком — expat. Хеши — те, что опубликованы
    // рядом с архивами в Homebrew (сверено 2026-09-28).
    Project {
        name: "expat",
        version: "2.8.5",
        url: "https://github.com/libexpat/libexpat/releases/download/R_2_8_5/expat-2.8.5.tar.xz",
        sha256: "1e727b8933ec51a77a9a9d9afcf8e688bce45d907c13e36ab7393fe36e703182",
        unpacked: "expat-2.8.5",
        // Только библиотека. Соль хеш-таблиц — `arc4random_buf` из libc, его
        // `configure` находит сам.
        how: Autotools::plain(&["--without-xmlwf", "--without-examples", "--without-tests", "--without-docbook"], &[]),
        installs: &["lib/libexpat.a", "include/expat.h", "lib/pkgconfig/expat.pc"],
    },
    Project {
        name: "fontconfig",
        version: "2.15.0",
        url: "https://www.freedesktop.org/software/fontconfig/release/fontconfig-2.15.0.tar.xz",
        sha256: "63a0658d0e06e0fa886106452b58ef04f21f58202ea02a94c39de0d3335d7c0e",
        unpacked: "fontconfig-2.15.0",
        how: How::Autotools(Autotools {
            // Пути **цели**: fontconfig вшивает их в библиотеку и в свой
            // `fonts.conf` — там, в системе, она и ищет настройки, шрифты и
            // кеш. `prefix` при этом — sysroot, куда ставятся библиотека и
            // заголовки.
            //
            // Основной `fonts.conf` — не в `/etc/fonts`, как у Linux, а в
            // `/usr/share/fontconfig`, внутри образа системы: `/etc` у
            // установленной системы лежит на разделе состояния и обновлением
            // не заменяется (фаза 48), и настройка, приехавшая с одной версией
            // fontconfig, осталась бы там при следующей. Файл этот и сам
            // говорит «не править, заменяется при обновлении». А место для
            // своих дополнений человека — `/etc/fonts/conf.d`: его основной
            // файл включает.
            //
            // Документация, переводы и iconv не нужны; XML — через expat, не
            // libxml2. Кеш шрифтов при сборке не строится: его строит
            // `fc-cache` цели, а не машины сборки.
            //
            // Хеш-таблицу имён своих свойств (`fcobjshash.h`) fontconfig
            // порождает при сборке утилитой машины сборки `gperf`: готовой в
            // архиве нет (см. шапку файла).
            configure: &[
                "--sysconfdir=/etc",
                "--localstatedir=/var",
                "--with-baseconfigdir=/usr/share/fontconfig",
                "--with-configdir=/etc/fonts/conf.d",
                "--with-default-fonts=/usr/share/fonts",
                "--with-cache-dir=/var/cache/fontconfig",
                "--with-templatedir=/usr/share/fontconfig/conf.avail",
                "--with-xmldir=/usr/share/xml/fontconfig",
                "--disable-docs",
                "--disable-nls",
                "--disable-iconv",
                "--disable-libxml2",
                "--disable-cache-build",
                // Случайные числа (имена временных файлов кеша): найдя
                // `random`, fontconfig берёт и `initstate`/`setstate`, а у
                // picolibc их нет — и видно это только на компоновке
                // программы. `lrand48` есть, следующим она берёт его.
                "ac_cv_func_random=no",
            ],
            // Библиотека без утилит `fc-*`. Каталоги **установки** её
            // настроек — в sysroot: `make install` иначе полез бы в
            // `/usr/share` и `/var` машины сборки. Вшитые пути это не трогает —
            // они у неё в других, заглавных переменных.
            make: &[
                "SUBDIRS=fontconfig fc-case fc-lang src",
                "baseconfigdir={prefix}/share/fontconfig",
                "fc_cachedir={prefix}/var/cache/fontconfig",
                "xmldir={prefix}/share/xml/fontconfig",
            ],
            keep_paths: "-DFC_;-DFONTCONFIG_;-DCONFIGDIR",
            shared: &[("share/fontconfig/fonts.conf", "fonts.conf")],
        }),
        installs: &[
            "lib/libfontconfig.a",
            "include/fontconfig/fontconfig.h",
            "lib/pkgconfig/fontconfig.pc",
            "share/fontconfig/fonts.conf",
        ],
    },
    Project {
        name: "cairo",
        version: "1.16.0",
        url: "https://cairographics.org/releases/cairo-1.16.0.tar.xz",
        sha256: "5e7b29b3f113ef870d1e3ecf8adf21f923396401604bda16d44be45e66052331",
        unpacked: "cairo-1.16.0",
        // Последняя версия с autotools. Поверхности — картинка в памяти, PNG,
        // PDF/SVG/PS (им хватает zlib); шрифты — freetype, выбор шрифта по
        // имени — fontconfig (61b: libgdiplus создаёт шрифт cairo из шаблона
        // fontconfig). Оконных систем чужих ОС нет.
        how: Autotools::plain(&[
            "--enable-ft=yes",
            "--enable-fc=yes",
            "--enable-png=yes",
            "--enable-xlib=no",
            "--enable-xcb=no",
            "--enable-quartz=no",
            "--enable-win32=no",
            "--enable-gobject=no",
            "--enable-trace=no",
            "--enable-interpreter=no",
            "--enable-symbol-lookup=no",
            "--disable-valgrind",
            // Порядок слов в `double` configure узнаёт, запустив программу, —
            // а при кросс-сборке запускать нечем. Обе наши архитектуры —
            // little-endian.
            "ax_cv_c_float_words_bigendian=no",
            // `locale_t` у picolibc — число, а cairo держит его указателем в
            // атомарной ячейке. Локаль ей нужна одна — «C», для чисел в PDF и
            // SVG, — и на этот случай у неё есть путь через `localeconv`.
            "ac_cv_func_newlocale=no",
            "ac_cv_func_strtod_l=no",
        ], &["SUBDIRS=src"]),
        installs: &["lib/libcairo.a", "include/cairo/cairo.h", "lib/pkgconfig/cairo.pc"],
    },
    // Шрифт для текста: DejaVu Sans. Не собирается — берётся готовым; рядом
    // едет его лицензия, этого она и требует.
    // TLS для программ на C (веха v0.10, решение Романа 17.10): libcurl, потом
    // браузер. Ветка 3.6 — долгой поддержки; 4.x перешла на один интерфейс PSA,
    // и libcurl знает её хуже.
    Project {
        name: "mbedtls",
        version: "3.6.7",
        url: "https://github.com/Mbed-TLS/mbedtls/releases/download/mbedtls-3.6.7/mbedtls-3.6.7.tar.bz2",
        sha256: "a7e8bcbec0e6f761b4af24f25677626b35f762f68eef79c08677a363212d11f6",
        unpacked: "mbedtls-3.6.7",
        how: How::MbedTls,
        installs: &[
            "lib/libmbedcrypto.a",
            "lib/libmbedx509.a",
            "lib/libmbedtls.a",
            "include/mbedtls/ssl.h",
            "include/psa/crypto.h",
        ],
    },
    // HTTP и HTTPS для программ на C (фаза 65d) — и программа `curl`. TLS —
    // mbedTLS выше, сжатие — zlib. Хеш — с curl.se/info (сверено 2026-10-17).
    Project {
        name: "curl",
        version: "8.23.0",
        url: "https://curl.se/download/curl-8.23.0.tar.gz",
        sha256: "e3de77cfa6367083c776a26647fc9f633b538c06c3baa73d931a252ac8f72b49",
        unpacked: "curl-8.23.0",
        how: Autotools::plain(
            &[
                "--with-mbedtls={prefix}",
                "--with-zlib={prefix}",
                // Корни — те же, что у `fetch` и `sysupdate`. Путь цели уходит
                // в `curl_config.h`, а не в ключ компилятора, и sh из Git его
                // не переписывает (см. `Autotools::keep_paths`).
                "--with-ca-bundle=/etc/ca.pem",
                "--without-ca-path",
                // Имена разрешает `getaddrinfo` поверх `SYS_RESOLVE`, сразу;
                // поток на каждое имя ничего не дал бы.
                "--disable-threaded-resolver",
                // Канал пробуждения `curl_multi_wakeup` — неблокирующий `pipe2`,
                // а каналы у нас только блокирующие (`F_SETFL` им отвечает
                // `ENOSYS`), и без него `curl_multi_init` отказывает целиком.
                // Будить чужой поток посреди ожидания программе `curl` не нужно;
                // понадобится — неблокирующие каналы в ядре, не обход здесь.
                "--disable-socketpair",
                // `memset_explicit` в libc есть, но picolibc объявляет его только
                // для C23, а `configure` проверяет одну компоновку — и curl
                // зовёт необъявленную функцию. Без него curl берёт
                // `explicit_bzero`, как у всякой newlib.
                "ac_cv_func_memset_explicit=no",
                // Чего в системе нет: IPv6, сокетов Unix, LDAP; HTTP/2, IDN,
                // PSL, Brotli и zstd — чужие библиотеки, которых нет в наборе.
                "--disable-ipv6",
                "--disable-unix-sockets",
                "--disable-ldap",
                "--disable-ldaps",
                "--without-nghttp2",
                "--without-libidn2",
                "--without-libpsl",
                "--without-brotli",
                "--without-zstd",
                "--without-libssh2",
                // Руководство встраивается в программу и пересобирается perl.
                "--disable-manual",
                "--disable-docs",
                // Дополнения для zsh и fish порождаются запуском самой `curl` —
                // программы цели, на машине сборки.
                "--without-zsh-functions-dir",
                "--without-fish-functions-dir",
            ],
            // `SUBDIRS` не сужается: у curl тесты и так вне сборки по
            // умолчанию, а переменная командной строки уходит и во вложенные
            // `make` — `include/` искал бы у себя `lib/`.
            &[],
        ),
        installs: &["lib/libcurl.a", "include/curl/curl.h", "bin/curl", "lib/pkgconfig/libcurl.pc"],
    },
    Project {
        name: "dejavu",
        version: "2.37",
        url: "https://github.com/dejavu-fonts/dejavu-fonts/releases/download/version_2_37/dejavu-fonts-ttf-2.37.tar.bz2",
        sha256: "fa9ca4d13871dd122f61258a80d01751d603b4d3ee14095d65453b4e846e17d7",
        unpacked: "dejavu-fonts-ttf-2.37",
        how: How::Files(&[("ttf/DejaVuSans.ttf", "DejaVuSans.ttf"), ("LICENSE", "DejaVu-LICENSE")]),
        installs: &[],
    },
    // Окна, ввод и звук для игр и мультимедиа (фаза 68b): на SDL2 стоит
    // большая часть открытых 2D-игр. Хеш — тот, что GitHub публикует рядом с
    // архивом релиза (`digest`, сверено 2026-10-17).
    Project {
        name: "sdl2",
        version: "2.32.10",
        url: "https://github.com/libsdl-org/SDL/releases/download/release-2.32.10/SDL2-2.32.10.tar.gz",
        sha256: "5f5993c530f084535c65a6879e9b26ad441169b3e25d789d83287040a9ca5165",
        unpacked: "SDL2-2.32.10",
        how: How::Sdl2,
        installs: &["lib/libSDL2.a", "include/SDL2/SDL.h", "include/SDL2/SDL_config_freeos.h", "lib/pkgconfig/sdl2.pc"],
    },
    // Микшер SDL (фаза 68e): звуковые эффекты и музыка поверх звука SDL — на
    // нём звук у doomgeneric и у многих игр. Своим `configure`; кодеки —
    // только встроенные в сам SDL_mixer (WAV, OGG через stb_vorbis, FLAC через
    // dr_flac, MP3 через minimp3), без чужих библиотек. MIDI выключен: его
    // проигрывателю нужны патчи инструментов, которых в системе нет; внешний
    // проигрыватель (`music-cmd`) — это `fork`. Хеш — `digest` релиза на
    // GitHub (сверено 2026-10-17).
    Project {
        name: "sdl2_mixer",
        version: "2.8.2",
        url: "https://github.com/libsdl-org/SDL_mixer/releases/download/release-2.8.2/SDL2_mixer-2.8.2.tar.gz",
        sha256: "938dff531d00ace2296557a6599abe6f34599e2f34f0a4a08a397e2ccac8b8f7",
        unpacked: "SDL2_mixer-2.8.2",
        how: Autotools::plain(
            &[
                "--disable-sdltest",
                "--disable-music-cmd",
                "--disable-music-midi",
                "--disable-music-mod",
                "--disable-music-opus",
                "--disable-music-wavpack",
                "--disable-music-gme",
                "--disable-music-ogg-vorbis",
                "--disable-music-ogg-tremor",
                "--disable-music-flac-libflac",
                "--disable-music-mp3-mpg123",
                "--enable-music-ogg-stb",
                "--enable-music-flac-drflac",
                "--enable-music-mp3-minimp3",
            ],
            &[],
        ),
        installs: &["lib/libSDL2_mixer.a", "include/SDL2/SDL_mixer.h", "lib/pkgconfig/SDL2_mixer.pc"],
    },
    // Первая настоящая игра на SDL2 (фаза 68d): Doom в виде doomgeneric —
    // Chocolate Doom, сведённый к пяти функциям платформы, с готовой из них
    // реализацией на SDL2. Релизов у проекта нет, поэтому архив — снимок
    // коммита; хеш снят с него (2026-10-17). GPL-2.0.
    Project {
        name: "doomgeneric",
        version: "e257a09",
        url: "https://github.com/ozkl/doomgeneric/archive/e257a09527062bfb986b6e5e0780839b6cbd5b71.tar.gz",
        sha256: "26f8f60daa6c6e4d3c01e5eac9fb700d592dede803d13ac848154ff356b2a2e7",
        unpacked: "doomgeneric-e257a09527062bfb986b6e5e0780839b6cbd5b71",
        how: How::Doomgeneric,
        installs: &["bin/doom"],
    },
    // Вторая игра (фаза 68f) — и первая, которая находит SDL2 обычным путём
    // порта: своим `configure` через `PKG_CHECK_MODULES(sdl2)` и `sdl2.pc`
    // набора. SDL Sopwith — биплан 1984 года, данные встроены в программу,
    // звук — PC-спикер через звук SDL. Таблицы рекордов — у человека, а не в
    // `/var/games`. GPL-2.0; хеш — `digest` релиза на GitHub.
    Project {
        name: "sopwith",
        version: "2.9.0",
        url: "https://github.com/fragglet/sdl-sopwith/releases/download/sdl-sopwith-2.9.0/sdl-sopwith-2.9.0.tar.gz",
        sha256: "93550d0cfddbdf19ef05c54e0b455999ba63da87f66d0cc371c89612ac04a0bb",
        unpacked: "sdl-sopwith-2.9.0",
        // Архиватор его `configure` не ищет (нет `AM_PROG_AR`), и `Makefile`
        // зовёт голый `ar` — при кросс-сборке его передают переменной.
        how: Autotools::plain(&["--with-hiscores-path="], &["AR={triple}-ar"]),
        installs: &["bin/sopwith"],
    },
    // JPEG для NetSurf (06.11): классическая libjpeg IJG — autotools, без
    // CMake (libjpeg-turbo собирается только им). Картинки на сайтах почти
    // все JPEG; раньше места не было — образ телефона упирался в 25 МиБ
    // recovery, теперь он в `boot`. Лицензия IJG (BSD-подобная); хеш снят с
    // архива 06.11.2026, совпадает с опубликованным для v9f.
    Project {
        name: "libjpeg",
        version: "9f",
        url: "https://www.ijg.org/files/jpegsrc.v9f.tar.gz",
        sha256: "04705c110cb2469caa79fb71fba3d7bf834914706e9641a4589485c1f832565b",
        unpacked: "jpeg-9f",
        how: Autotools::plain(&["--disable-shared"], &[]),
        installs: &["lib/libjpeg.a", "include/jpeglib.h"],
    },
    // Лёгкий браузер (начато 03.11): NetSurf с фронтендом framebuffer на
    // libnsfb, сеть — curl выше, PNG — libpng выше, JPEG — libjpeg выше, BMP и GIF — свои
    // библиотеки NetSurf. Без JavaScript. GPL-2.0 (браузер), MIT (библиотеки).
    // Хеш опубликованного рядом нет — снят с архива 03.11.2026.
    Project {
        name: "netsurf",
        version: "3.11",
        url: "https://download.netsurf-browser.org/netsurf/releases/source-full/netsurf-all-3.11.tar.gz",
        sha256: "4dea880ff3c2f698bfd62c982b259340f9abcd7f67e6c8eb2b32c61f71644b7b",
        unpacked: "netsurf-all-3.11",
        how: How::NetSurf,
        installs: &[
            "bin/netsurf",
            "share/netsurf/Messages",
            "share/netsurf/default.css",
            "lib/libnsfb.a",
            "lib/libcss.a",
            "lib/libdom.a",
            "lib/libhubbub.a",
        ],
    },
    // Данные для неё — Freedoom: Phase 1, свободная замена Doom (BSD). Хеш —
    // из подписанного `freedoom-0.13.0-CHECKSUM` рядом с архивом.
    Project {
        name: "freedoom",
        version: "0.13.0",
        url: "https://github.com/freedoom/freedoom/releases/download/v0.13.0/freedoom-0.13.0.zip",
        sha256: "3f9b264f3e3ce503b4fb7f6bdcb1f419d93c7b546f4df3e874dd878db9688f59",
        unpacked: "freedoom-0.13.0",
        how: How::Games(&[("freedoom1.wad", "freedoom1.wad"), ("COPYING.txt", "freedoom-COPYING.txt")]),
        installs: &[],
    },
    // Стандартная библиотека C++ (фаза 70d) — ради llama.cpp, а за ней всего,
    // что написано на C++. Версия — та же, что у clang набора (22.1.8): заголовки
    // libc++ рассчитаны на свой компилятор. Хеш — `digest` архива в релизе
    // LLVM на GitHub (сверено 2026-10-22). Apache-2.0 с исключением LLVM.
    Project {
        name: "libcxx",
        version: "22.1.8",
        url: "https://github.com/llvm/llvm-project/releases/download/llvmorg-22.1.8/llvm-project-22.1.8.src.tar.xz",
        sha256: "922f1817a0df7b1489272d18134ee0087a8b068828f87ac63b9861b1a9965888",
        unpacked: "llvm-project-22.1.8.src",
        how: How::LlvmRuntimes,
        installs: &["lib/libc++.a", "lib/libc++abi.a", "lib/libunwind.a", "include/c++/v1/__config", "bin/cxxdemo"],
    },
    // Языковые модели на процессоре (фаза 70d): ggml и llama.cpp. Архив —
    // метка выпуска на GitHub, хеш снят с него (2026-10-22). MIT.
    Project {
        name: "llama",
        version: "0.7.0",
        url: "https://github.com/ggml-org/llama.cpp/archive/refs/tags/v0.7.0.tar.gz",
        sha256: "55d67acf3ad2ad747a9bbeb75f9f0e173dbcc0d1753a471038a90c819421c5e1",
        unpacked: "llama.cpp-0.7.0",
        how: How::LlamaCpp(&["llama-simple", "llama-completion", "llama-bench"]),
        installs: &["bin/llama-simple", "bin/llama-completion", "bin/llama-bench"],
    },
    // Модель для проверки: stories15M (llama2.c Андрея Карпаты, обучена на
    // TinyStories), в GGUF у ggml-org, Q4_0, 19 МБ. Пишет детские сказки
    // по-английски — узнаваемый текст из 15 миллионов параметров, который в
    // QEMU появляется за секунды. Хеш — LFS-`oid` файла на Hugging Face
    // (сверено 2026-10-22). MIT.
    Project {
        name: "stories15m",
        version: "q4_0",
        url: "https://huggingface.co/ggml-org/models/resolve/main/tinyllamas/stories15M-q4_0.gguf",
        sha256: "66967fbece6dbe97886593fdbb73589584927e29119ec31f08090732d1861739",
        unpacked: "stories15M-q4_0.gguf",
        how: How::Model,
        installs: &[],
    },
    // Корень для программ Linux (фаза 71b): glibc, bash, coreutils из Debian 12.
    // Адреса и хеши пакетов — в `crate::debian`; здесь хеш индекса `Packages`
    // bookworm, из которого они выписаны (2026-10-22).
    Project {
        name: "debian",
        version: "12",
        url: "https://snapshot.debian.org/archive/debian/20261020T000000Z/dists/bookworm/main/binary-amd64/Packages.xz",
        sha256: "9e0b5aabb2465b3d2e7a7fe27f9913846277833f7a2826e7767acccff5b588c5",
        unpacked: "debian",
        how: How::Debian,
        installs: &[],
    },
    // Chromium (фазы 71h, 71i): `chromium` и библиотеки, которые он
    // загружает; индекс — тот же `Packages` bookworm.
    Project {
        name: "chromium",
        version: "150",
        url: "https://snapshot.debian.org/archive/debian/20261020T000000Z/dists/bookworm/main/binary-amd64/Packages.xz",
        sha256: "9e0b5aabb2465b3d2e7a7fe27f9913846277833f7a2826e7767acccff5b588c5",
        unpacked: "debian",
        how: How::Chromium,
        installs: &[],
    },
    // Java для программ Linux: JBR из архива Rider (адрес и хеш — в
    // `crate::java`, архив качает он сам и держит в кеше: 2,4 ГБ).
    Project {
        name: "java",
        version: "25",
        url: crate::java::RIDER_URL,
        sha256: crate::java::RIDER_SHA256,
        unpacked: "rider",
        how: How::Java,
        installs: &[],
    },
    // Proton (12.11): готовая сборка GE-Proton и свои зависимости из Debian;
    // архив в полгигабайта — только по имени или с `FOSSAI_WITH_PROTON=1`.
    Project {
        name: "proton",
        version: "11",
        url: crate::proton::URL,
        sha256: crate::proton::SHA256,
        unpacked: "proton",
        how: How::Proton,
        installs: &[],
    },
    // OBS Studio (23.11): obs-studio Debian 13 и его библиотеки; адреса и
    // хеши — в `crate::obs`, здесь — главный пакет.
    Project {
        name: "obs",
        version: "30",
        url: "https://snapshot.debian.org/archive/debian/20261020T000000Z/pool/main/o/obs-studio/obs-studio_30.2.3+dfsg-3_amd64.deb",
        sha256: "25c24a956f35db063d847dc5797c79ce50eb7931842d6b8201f22b9cfe16d2ee",
        unpacked: "debian",
        how: How::Obs,
        installs: &[],
    },
    // VLC 3.0 (24.11): vlc Debian 13 и его библиотеки; адреса и хеши — в
    // `crate::vlc`, здесь — главный пакет.
    Project {
        name: "vlc",
        version: "3.0",
        url: "https://snapshot.debian.org/archive/debian/20261020T000000Z/pool/main/v/vlc/vlc-bin_3.0.23-0+deb13u1_amd64.deb",
        sha256: "116a6af7bb48414475ae4ec9c852fd440370bfdb4604ad442df5697adf010ffe",
        unpacked: "debian",
        how: How::Vlc,
        installs: &[],
    },
    // 7-Zip 26.06 (24.11): консольный `7zz` — адрес и хеш в `crate::sevenzip`
    // (качает и собирает он сам; его же зовёт сборка образа).
    Project {
        name: "7zip",
        version: crate::sevenzip::VERSION,
        url: "https://github.com/ip7z/7zip/releases/download/26.06/7z2606-src.tar.xz",
        sha256: "a4e374c8f864f51df48c2cfd0e1413ec3b2ea030deae852d6a655402ebb61ac4",
        unpacked: "7zip-26.06",
        how: How::SevenZip,
        installs: &["bin/7zz"],
    },
    // Rupor (24.11): the Linux client (dotnet publish of Roman's sources) in
    // a rootful Xwayland; the Debian packages and their hashes are in
    // `crate::rupor`, here - the main one (Xwayland).
    Project {
        name: "rupor",
        version: crate::rupor::VERSION,
        url: "https://snapshot.debian.org/archive/debian/20261020T000000Z/pool/main/x/xwayland/xwayland_24.1.6-1_amd64.deb",
        sha256: crate::rupor::MAIN_DEB.1,
        unpacked: "debian",
        how: How::Rupor,
        installs: &[],
    },
    // Node.js 24 LTS (29.11): the official linux-x64 build from nodejs.org,
    // plus git, ripgrep and OpenSSH from Debian 12 - for AI coding agents.
    Project {
        name: "nodejs",
        version: crate::nodejs::VERSION,
        url: crate::nodejs::URL,
        sha256: crate::nodejs::SHA256,
        unpacked: "nodejs",
        how: How::Nodejs,
        installs: &[],
    },
    // .NET 10 (21.12): the official ASP.NET Core Runtime and SDK archives for
    // linux-x64 (`crate::dotnet`: versions and SHA-512 of releases.json) -
    // network components `dotnet` and `dotnet-sdk`; only by name.
    Project {
        name: "dotnet",
        version: crate::dotnet::RUNTIME_VERSION,
        url: crate::dotnet::RUNTIME_URL,
        sha256: crate::dotnet::RUNTIME_SHA256,
        unpacked: "dotnet",
        how: How::Dotnet,
        installs: &[],
    },
];

/// Собрать чужие проекты под все указанные архитектуры: все или только
/// названные в `only`.
///
/// `only` — для пересборки одного проекта после правки набора или его ключей:
/// всё целиком — это полчаса, из них двадцать минут — cairo. Зависимости он
/// не пересобирает: названный проект строится поверх того, что уже в sysroot.
pub fn build_all(arches: &[Arch], refresh: bool, only: &[String]) -> Result<()> {
    if let Some(unknown) = only.iter().find(|name| !PROJECTS.iter().any(|project| project.name == name.as_str())) {
        let known: Vec<&str> = PROJECTS.iter().map(|project| project.name).collect();
        bail!("нет чужого проекта «{unknown}»; есть: {}", known.join(", "));
    }
    for project in PROJECTS.iter().filter(|project| only.is_empty() || only.iter().any(|name| name == project.name)) {
        if project.how == How::Debian {
            for &arch in arches {
                crate::debian::build(arch)?;
            }
            continue;
        }
        if project.how == How::Chromium {
            for &arch in arches {
                crate::chromium::build(arch)?;
            }
            continue;
        }
        if project.how == How::Java {
            // Java — из дистрибутива Rider (2,4 ГБ): только по имени или с
            // `FOSSAI_WITH_RIDER=1` (Rider отложен, 06.11).
            if only.is_empty() && !crate::rider::enabled() {
                say!("java пропущена: Rider отложен (FOSSAI_WITH_RIDER=1 или --only java)");
                continue;
            }
            for &arch in arches {
                crate::java::build(arch)?;
            }
            continue;
        }
        if project.how == How::Proton {
            if only.is_empty() && !crate::proton::enabled() {
                say!("proton пропущен: FOSSAI_WITH_PROTON=1 или --only proton");
                continue;
            }
            for &arch in arches {
                crate::proton::build(arch)?;
            }
            // Игра на нём (шаг 8): Trackmania Nations Forever.
            if crate::tmnf::enabled() {
                crate::tmnf::build()?;
            } else {
                say!("tmnf пропущен (только для тестов): FOSSAI_WITH_TMNF=1");
            }
            continue;
        }
        if project.how == How::Obs {
            if only.is_empty() && !crate::obs::enabled() {
                say!("obs пропущен: FOSSAI_WITH_OBS=1 или --only obs");
                continue;
            }
            for &arch in arches {
                crate::obs::build(arch)?;
            }
            continue;
        }
        if project.how == How::Vlc {
            if only.is_empty() && !crate::vlc::enabled() {
                say!("vlc пропущен: FOSSAI_WITH_VLC=1 или --only vlc");
                continue;
            }
            for &arch in arches {
                crate::vlc::build(arch)?;
            }
            continue;
        }
        if project.how == How::SevenZip {
            for &arch in arches {
                crate::sevenzip::build(arch)?;
            }
            continue;
        }
        if project.how == How::Rupor {
            if only.is_empty() && !crate::rupor::enabled() {
                say!("rupor skipped: FOSSAI_WITH_RUPOR=1 or --only rupor");
                continue;
            }
            for &arch in arches {
                crate::rupor::build(arch)?;
            }
            continue;
        }
        if project.how == How::Dotnet {
            if only.is_empty() {
                say!("dotnet skipped: --only dotnet (network components dotnet, dotnet-sdk)");
                continue;
            }
            for &arch in arches {
                crate::dotnet::build(arch)?;
            }
            continue;
        }
        if project.how == How::Nodejs {
            if only.is_empty() && !crate::nodejs::enabled() {
                say!("nodejs skipped: FOSSAI_WITH_NODE=1 or --only nodejs");
                continue;
            }
            for &arch in arches {
                crate::nodejs::build(arch)?;
            }
            continue;
        }
        let source = fetch(project, refresh)?;
        if project.how == How::Model {
            let dir = cbuild::games_dir();
            fs::create_dir_all(&dir)?;
            fs::copy(&source, dir.join(project.unpacked))
                .with_context(|| format!("не удалось положить {}", source.display()))?;
            say!("{} {}: {}", project.name, project.version, dir.join(project.unpacked).display());
            continue;
        }
        if let How::Games(files) = project.how {
            let dir = cbuild::games_dir();
            fs::create_dir_all(&dir)?;
            for (from, to) in files {
                fs::copy(source.join(from), dir.join(to))
                    .with_context(|| format!("не удалось положить {from} из {}", project.name))?;
            }
            say!("{} {}: {} файл(а) в {}", project.name, project.version, files.len(), dir.display());
            continue;
        }
        if let How::Files(files) = project.how {
            let dir = cbuild::fonts_dir();
            fs::create_dir_all(&dir)?;
            for (from, to) in files {
                fs::copy(source.join(from), dir.join(to))
                    .with_context(|| format!("не удалось положить {from} из {}", project.name))?;
            }
            say!("{} {}: {} файл(а) в {}", project.name, project.version, files.len(), dir.display());
            continue;
        }
        for &arch in arches {
            say!("=== {} {} для {} ===", project.name, project.version, arch.name());
            build(project, &source, arch)?;
        }
        if let (How::Autotools(own), Some(&last)) = (project.how, arches.last()) {
            let dir = cbuild::fonts_dir();
            for (from, to) in own.shared {
                fs::create_dir_all(&dir)?;
                fs::copy(cbuild::sysroot(last).join(from), dir.join(to))
                    .with_context(|| format!("не удалось положить {from} из {}", project.name))?;
                say!("{} {}: {from} -> {}", project.name, project.version, dir.join(to).display());
            }
        }
    }
    Ok(())
}

/// Адрес архива и его зеркала, по порядку (18.12). Те же файлы: архив всё
/// равно сверяется по SHA-256.
fn mirrors(url: &str) -> Vec<String> {
    const SAME: [(&str, &[&str]); 1] = [(
        "https://download.savannah.gnu.org/releases/",
        &["https://download-mirror.savannah.gnu.org/releases/", "https://mirrors.kernel.org/nongnu/"],
    )];
    let mut out = vec![url.to_string()];
    for (prefix, others) in SAME {
        if let Some(rest) = url.strip_prefix(prefix) {
            out.extend(others.iter().map(|other| format!("{other}{rest}")));
        }
    }
    out
}

/// Принести архив и распаковать его. Возвращает каталог с исходниками.
///
/// Распакованное дерево считается **эталонным и неприкосновенным**: собирается
/// не оно, а его копия. Так «правок не было» — не обещание, а наблюдаемое
/// свойство.
fn fetch(project: &Project, refresh: bool) -> Result<PathBuf> {
    let root = dir();
    fs::create_dir_all(&root)?;
    let source = root.join(project.unpacked);
    let model = project.how == How::Model;
    if (source.is_dir() || (model && source.is_file())) && !refresh {
        say!("исходники на месте: {}", source.display());
        return Ok(source);
    }
    if refresh {
        let _ = fs::remove_dir_all(&source);
    }

    // Имя — из адреса: архивы бывают и `.tar.gz`, и `.tar.xz`.
    let archive = root.join(project.url.rsplit('/').next().unwrap_or(project.name));
    if !archive.is_file() || refresh {
        // Зеркала (18.12): download.savannah.gnu.org не ответил раннеру GitHub
        // (curl 28 через 134 с, прогон 50092758211) - freetype, а за ним
        // fontconfig и cairo не собрались, и кеш набора CI остался без них.
        // Архив сверяется по SHA-256 ниже, так что откуда он - неважно.
        let mut failed = Vec::new();
        for url in mirrors(project.url) {
            say!("> curl {url}");
            let status = Command::new("curl")
                .arg("--location")
                .arg("--fail")
                .arg("--silent")
                .arg("--show-error")
                .args(["--connect-timeout", "30", "--retry", "3", "--retry-delay", "5"])
                .arg("--output")
                .arg(&archive)
                .arg(&url)
                .status()
                .context("не удалось запустить curl — нет доступа в сеть?")?;
            if status.success() {
                failed.clear();
                break;
            }
            let _ = fs::remove_file(&archive);
            failed.push(format!("{url} ({status})"));
        }
        if !failed.is_empty() {
            bail!("не скачался {}: {}", project.name, failed.join("; "));
        }
    }

    let bytes = fs::read(&archive)?;
    let mut hasher = fpk::Hasher::new();
    hasher.update(&bytes);
    let got = hex(&hasher.finish());
    if got != project.sha256 {
        // Файл не удаляется намеренно: чтобы человек мог посмотреть, что именно
        // приехало. Удалённый «неправильный» файл — это отладка вслепую.
        bail!(
            "хеш {} не тот, что ожидался:\n  приехало {got}\n  ожидалось {}\n\
             Файл оставлен: {}",
            archive.display(),
            project.sha256,
            archive.display()
        );
    }
    say!("хеш архива совпал: {got}");
    // Модель — сам файл: распаковывать нечего.
    if model {
        return Ok(archive);
    }

    // tar of Windows (bsdtar) opens zip as well; GNU tar does not.
    let zip = !cfg!(windows) && archive.extension().is_some_and(|ext| ext == "zip");
    let mut tar = Command::new(if zip { "unzip" } else { "tar" });
    tar.current_dir(&root);
    if zip {
        tar.args(["-q", "-o"]).arg(archive.file_name().unwrap());
    } else {
        // `-xf` без буквы сжатия: tar узнаёт gzip и xz по содержимому.
        tar.arg("-xf").arg(archive.file_name().unwrap());
    }
    if project.how == How::LlvmRuntimes {
        tar.args(["--exclude", "*/test/*"]);
        tar.args(LLVM_MEMBERS.iter().map(|member| format!("{}/{member}", project.unpacked)));
    }
    let status = tar.status().context("не удалось запустить tar")?;
    if !status.success() {
        bail!("не распаковался {} ({status})", archive.display());
    }
    if !source.is_dir() {
        bail!(
            "архив распакован, но каталога {} нет — имя внутри архива другое",
            source.display()
        );
    }
    Ok(source)
}

/// Распакованные исходники другого проекта — для того, кто собирает из них
/// своё (NetSurf берёт zlib и libpng для своих инструментов сборки).
pub(crate) fn source_dir(name: &str) -> Result<PathBuf> {
    let project = PROJECTS
        .iter()
        .find(|project| project.name == name)
        .with_context(|| format!("нет чужого проекта «{name}»"))?;
    let source = dir().join(project.unpacked);
    if !source.is_dir() {
        bail!("нет исходников {}\nСобрать: cargo xtask thirdparty --only {name}", source.display());
    }
    Ok(source)
}

/// Собрать один проект под одну архитектуру и установить его в sysroot.
fn build(project: &Project, source: &Path, arch: Arch) -> Result<()> {
    let sysroot = cbuild::sysroot(arch);
    if !sysroot.join("lib/crt0.o").is_file() {
        bail!("набор не установлен для {}\nСобрать: cargo xtask sdk", arch.name());
    }
    let work = dir().join(format!("{}-{}", project.name, arch.name()));
    // Каждый раз с чистого дерева: `configure` кеширует результаты проверок в
    // самом `Makefile`, и второй прогон после правки набора собрал бы старыми.
    let _ = fs::remove_dir_all(&work);
    // CMake собирает вне дерева исходников: копия не нужна, каталог `work` —
    // только каталог сборки.
    // NetSurf копирует дерево сам: в нём символические ссылки, которых
    // `copy_tree` не видит (см. `crate::netsurf`).
    if matches!(project.how, How::LlvmRuntimes | How::LlamaCpp(_) | How::NetSurf) {
        fs::create_dir_all(&work)?;
    } else {
        copy_tree(source, &work)?;
    }

    let triple = cbuild::c_target(arch).sdk_triple();
    let prefix = to_posix(&sysroot);

    match project.how {
        How::LlvmRuntimes => {
            // Заголовки прошлой сборки убираются: обёртка, увидев их, решила
            // бы, что библиотека уже есть, и собирала бы её против неё самой.
            let _ = fs::remove_dir_all(sysroot.join("include/c++"));
            run_cmake(
                &source.join("runtimes"),
                &work,
                arch,
                &[
                    "-DCMAKE_BUILD_TYPE=Release",
                    &format!("-DCMAKE_INSTALL_PREFIX={prefix}"),
                    // Проверки компилятора — без компоновки: программу на C++
                    // скомпоновать ещё не с чем, её библиотеку здесь и собирают.
                    "-DCMAKE_TRY_COMPILE_TARGET_TYPE=STATIC_LIBRARY",
                    // Обёртка без libc++ выключает исключения и RTTI; самой
                    // libc++ они нужны (libunwind выключает их себе сама — её
                    // флаг идёт позже).
                    //
                    // `_POSIX_TIMERS` — только здесь: `steady_clock` libc++
                    // берёт из `clock_gettime(CLOCK_MONOTONIC)`, но узнаёт о нём
                    // по этому макросу, а он обещает и таймеры POSIX
                    // (`timer_create`), которых в системе нет. Объявить его
                    // всем программам значило бы соврать чужим `configure`;
                    // libc++ из всего обещанного зовёт одни часы.
                    //
                    // `-Wno-c++11-narrowing` — ради `regex.cpp`: маски классов
                    // символов у newlib и picolibc — `char`, и на x86-64, где
                    // `char` знаковый, `blank` (0x80) — это −128, которое в
                    // `unsigned short` таблицы имён классов не сужается без
                    // потерь. LLVM проверяет libc++ с picolibc только на ARM, где
                    // `char` беззнаковый. Значение, приведённое обратно к
                    // `char`, остаётся 0x80 — классы работают; лишнее только
                    // то, что `[[:blank:]]` вслед за `[[:print:]]` принимает `_`.
                    "-DCMAKE_CXX_FLAGS=-fexceptions -frtti -D_POSIX_TIMERS=1 -Wno-c++11-narrowing",
                    "-DLLVM_ENABLE_RUNTIMES=libunwind;libcxxabi;libcxx",
                    "-DRUNTIMES_USE_LIBC=picolibc",
                    "-DLLVM_INCLUDE_TESTS=OFF",
                    "-DLLVM_INCLUDE_DOCS=OFF",
                    // libunwind без динамического компоновщика: таблицы
                    // раскрутки ищет по границам из `freeos-cxx.ld`.
                    "-DLIBUNWIND_IS_BAREMETAL=ON",
                    "-DLIBUNWIND_ENABLE_SHARED=OFF",
                    "-DLIBUNWIND_ENABLE_STATIC=ON",
                    "-DLIBUNWIND_INCLUDE_TESTS=OFF",
                    "-DLIBCXXABI_ENABLE_SHARED=OFF",
                    "-DLIBCXXABI_ENABLE_STATIC=ON",
                    "-DLIBCXXABI_USE_LLVM_UNWINDER=ON",
                    "-DLIBCXXABI_ENABLE_STATIC_UNWINDER=ON",
                    "-DLIBCXXABI_INCLUDE_TESTS=OFF",
                    "-DLIBCXX_ENABLE_SHARED=OFF",
                    "-DLIBCXX_ENABLE_STATIC=ON",
                    "-DLIBCXX_CXX_ABI=libcxxabi",
                    "-DLIBCXX_HAS_PTHREAD_API=ON",
                    "-DLIBCXX_ENABLE_TIME_ZONE_DATABASE=OFF",
                    "-DLIBCXX_INCLUDE_BENCHMARKS=OFF",
                    "-DLIBCXX_INCLUDE_TESTS=OFF",
                    // Модули C++20 ставятся отдельным деревом, которое никто
                    // здесь не читает.
                    "-DLIBCXX_INSTALL_MODULES=OFF",
                    // Как в `Armv7M-picolibc.cmake`: где разделяемых библиотек
                    // нет, CMake превращает их цели в статические, и имена
                    // столкнулись бы (CMake issue 25759).
                    "-DLIBCXX_SHARED_OUTPUT_NAME=c++-shared",
                    "-DLIBCXXABI_SHARED_OUTPUT_NAME=c++abi-shared",
                    "-DLIBUNWIND_SHARED_OUTPUT_NAME=unwind-shared",
                ],
            )?;
            run_ninja(&work, &[], &format!("ninja libcxx {}", arch.name()))?;
            run_ninja(&work, &["install"], &format!("ninja install libcxx {}", arch.name()))?;
            // Проверочная программа — обычной обёрткой `c++`, как собрал бы
            // её всякий: если библиотека не компонуется, это видно здесь, а
            // не на середине сборки llama.cpp.
            fs::create_dir_all(sysroot.join("bin"))?;
            let demo = crate::paths::workspace_root().join("libc/examples/cxxdemo.cpp");
            let mut cmd = Command::new(sdk::tool_path(arch, "c++"));
            cmd.args(["-O2", "-std=c++17"]).arg(&demo).arg("-o").arg(sysroot.join("bin/cxxdemo"));
            run(cmd, &format!("c++ cxxdemo {}", arch.name()))?;
        }
        How::LlamaCpp(programs) => {
            let mut options = vec![
                "-DCMAKE_BUILD_TYPE=Release".to_string(),
                "-DBUILD_SHARED_LIBS=OFF".into(),
                // Под процессор машины сборки собирать нельзя — запускать
                // будут на другой; набор векторных команд назван ниже.
                "-DGGML_NATIVE=OFF".into(),
                "-DGGML_OPENMP=OFF".into(),
                "-DGGML_CCACHE=OFF".into(),
                "-DLLAMA_BUILD_TESTS=OFF".into(),
                "-DLLAMA_BUILD_SERVER=OFF".into(),
                "-DLLAMA_BUILD_APP=OFF".into(),
                "-DLLAMA_BUILD_UI=OFF".into(),
                // Скачивание моделей по HTTPS (OpenSSL) и запуск процессов — не
                // нужны: модель приносят файлом.
                "-DLLAMA_OPENSSL=OFF".into(),
                "-DLLAMA_SUBPROCESS=OFF".into(),
            ];
            if arch == Arch::X86_64 {
                // Наименьшее общее у машин, на которых систему запускают:
                // AVX есть с Sandy Bridge (2011, ноутбук K53SD), AVX2, FMA и
                // F16C — с Haswell и Ivy Bridge, их у него нет.
                options.extend(
                    ["-DGGML_SSE42=ON", "-DGGML_AVX=ON", "-DGGML_AVX2=OFF", "-DGGML_FMA=OFF", "-DGGML_F16C=OFF", "-DGGML_BMI2=OFF"]
                        .map(String::from),
                );
            }
            let options: Vec<&str> = options.iter().map(String::as_str).collect();
            run_cmake(source, &work, arch, &options)?;
            let mut targets = vec!["-j6"];
            targets.extend(programs.iter().copied());
            run_ninja(&work, &targets, &format!("ninja llama {}", arch.name()))?;
            fs::create_dir_all(sysroot.join("bin"))?;
            for program in programs {
                fs::copy(work.join("bin").join(program), sysroot.join("bin").join(program))
                    .with_context(|| format!("{program} собрался, но программы нет в {}", work.join("bin").display()))?;
            }
        }
        How::Configure => {
            // `--static`: разделяемых библиотек в этой системе нет вовсе — нет
            // ни динамического компоновщика, ни отображения чужого образа в
            // чужое адресное пространство. Просить их у zlib значило бы
            // получить отказ на шаге, к набору отношения не имеющем.
            run_shell(
                &work,
                &format!("CHOST={triple} ./configure --static --prefix={prefix}"),
                &format!("configure {} {}", project.name, arch.name()),
            )?;
            run_make(&work, &["libz.a"], &format!("make {}", arch.name()))?;
            run_make(&work, &["install"], &format!("make install {}", arch.name()))?;
        }
        How::Autotools(own) => {
            replace_config_sub(&work)?;
            let keep = (!own.keep_paths.is_empty()).then_some(own.keep_paths);
            // `--disable-shared`: разделяемых библиотек в системе нет (см. zlib
            // выше). Инструменты `configure` находит по приставке триплета —
            // и `pkg-config` тоже: у набора он свой и смотрит только в sysroot.
            run_shell(
                &work,
                &format!(
                    // `LD` — явно: libtool ищет компоновщик, спрашивая компилятор
                    // `-print-prog-name=ld`, и нашего по такому вопросу не находит
                    // (так было и с Mono, фаза 58b).
                    // `CXX`/`CXXCPP` — по той же причине: libtool проверяет C++ у
                    // всякого проекта, а `g++` с приставкой в наборе нет.
                    "./configure --host={triple} --prefix={prefix} --disable-shared --enable-static \
                     LD={triple}-ld CXX={triple}-cc CXXCPP=\"{triple}-cc -E\" {}",
                    own.configure.join(" ").replace("{prefix}", &prefix)
                ),
                &format!("configure {} {}", project.name, arch.name()),
            )?;
            // `SHELL` — путь к sh без пробела: `make` из winget подставляет его
            // в рецепты libtool без кавычек, и «C:/Program Files/…» ломает
            // первую же команду (так было и с Mono, фаза 58b).
            let shell = format!("SHELL={}", make_shell()?);
            let vars: Vec<String> = own
                .make
                .iter()
                .map(|var| var.replace("{prefix}", &prefix).replace("{triple}", triple))
                .collect();
            let mut build: Vec<&str> = vec!["-j6", &shell];
            build.extend(vars.iter().map(String::as_str));
            let mut install: Vec<&str> = vec!["install", &shell];
            install.extend(vars.iter().map(String::as_str));
            run_make_keeping(&work, &build, keep, &format!("make {} {}", project.name, arch.name()))?;
            run_make_keeping(&work, &install, keep, &format!("make install {} {}", project.name, arch.name()))?;
        }
        // Файлы не собираются: их кладёт `build_all`, один раз на обе
        // архитектуры.
        How::Files(_) | How::Games(_) | How::Model | How::Debian | How::Chromium | How::Java | How::Proton | How::Obs | How::Vlc | How::SevenZip | How::Rupor | How::Nodejs | How::Dotnet => {
            return Ok(());
        }
        How::NetSurf => crate::netsurf::build(source, &work, arch)?,
        How::Doomgeneric => {
            let game = work.join("doomgeneric");
            // Список объектов — из его же `Makefile.sdl`, без трёх звуковых
            // (см. [`How::Doomgeneric`]).
            let makefile = fs::read_to_string(game.join("Makefile.sdl"))?;
            let line = makefile
                .lines()
                .find(|line| line.starts_with("SRC_DOOM"))
                .context("в Makefile.sdl нет SRC_DOOM")?;
            // Со звуком — если собран SDL2_mixer (фаза 68e): весь список и
            // `FEATURE_SOUND`, как в самом `Makefile.sdl`.
            let sound = sysroot.join("lib/libSDL2_mixer.a").is_file();
            let objects: Vec<&str> = line
                .split_once('=')
                .map_or("", |(_, list)| list)
                .split_whitespace()
                .filter(|object| sound || !["i_sdlsound.o", "i_sdlmusic.o", "mus2mid.o"].contains(object))
                .collect();
            let shell = format!("SHELL={}", make_shell()?);
            let cc = format!("CC={triple}-cc");
            let cflags = format!(
                "CFLAGS=-O2 -I{prefix}/include/SDL2{}",
                if sound { " -DFEATURE_SOUND" } else { "" }
            );
            let ldflags = format!("LDFLAGS=-L{prefix}/lib");
            let libs = if sound { "LIBS=-lSDL2_mixer -lSDL2 -lfreeos -lm" } else { "LIBS=-lSDL2 -lfreeos -lm" };
            let src = format!("SRC_DOOM={}", objects.join(" "));
            run_make(
                &game,
                &["-f", "Makefile.sdl", "-j6", &shell, &cc, &cflags, &ldflags, libs, &src],
                &format!("make doomgeneric {}{}", arch.name(), if sound { " со звуком" } else { " без звука" }),
            )?;
            fs::create_dir_all(sysroot.join("bin"))?;
            fs::copy(game.join("doomgeneric"), sysroot.join("bin/doom"))
                .context("doomgeneric собрался, но программы нет")?;
        }
        How::MbedTls => {
            let ports = crate::paths::workspace_root().join("ports/mbedtls");
            // Настройки — в конец копии `mbedtls_config.h`: их увидят и сама
            // библиотека, и libcurl, собранный с заголовками из набора.
            let config = work.join("include/mbedtls/mbedtls_config.h");
            let mut text = fs::read_to_string(&config)
                .with_context(|| format!("нет {}", config.display()))?;
            text.push_str(&fs::read_to_string(ports.join("freeos-config.h"))?);
            fs::write(&config, text)?;
            fs::copy(ports.join("freeos.c"), work.join("library/freeos_platform.c"))?;
            run_shell(
                &work,
                &format!(
                    "make -C library CC={triple}-cc AR={triple}-ar CFLAGS=-O2 \
                     libmbedcrypto.a libmbedx509.a libmbedtls.a && \
                     {triple}-cc -O2 -Iinclude -c library/freeos_platform.c -o library/freeos_platform.o && \
                     {triple}-ar rcs library/libmbedcrypto.a library/freeos_platform.o"
                ),
                &format!("make mbedtls {}", arch.name()),
            )?;
            run_shell(
                &work,
                &format!(
                    "mkdir -p {prefix}/include {prefix}/lib && \
                     cp -r include/mbedtls include/psa {prefix}/include/ && \
                     cp library/libmbedcrypto.a library/libmbedx509.a library/libmbedtls.a {prefix}/lib/"
                ),
                &format!("install mbedtls {}", arch.name()),
            )?;
        }
        How::Sdl2 => {
            let ports = crate::paths::workspace_root().join("ports/sdl2");
            fs::copy(ports.join("SDL_config_freeos.h"), work.join("include/SDL_config_freeos.h"))?;
            fs::create_dir_all(work.join("src/video/freeos"))?;
            fs::copy(ports.join("video/SDL_freeosvideo.c"), work.join("src/video/freeos/SDL_freeosvideo.c"))?;
            fs::create_dir_all(work.join("src/audio/freeos"))?;
            fs::copy(ports.join("audio/SDL_freeosaudio.c"), work.join("src/audio/freeos/SDL_freeosaudio.c"))?;
            fs::copy(ports.join("Makefile.freeos"), work.join("Makefile.freeos"))?;
            run_shell(
                &work,
                &format!("patch -p1 -i {}", to_posix(&ports.join("freeos.patch"))),
                &format!("patch sdl2 {}", arch.name()),
            )?;
            let shell = format!("SHELL={}", make_shell()?);
            let cc = format!("CC={triple}-cc");
            let ar = format!("AR={triple}-ar");
            let install_prefix = format!("PREFIX={prefix}");
            run_make(&work, &["-f", "Makefile.freeos", "-j6", &shell, &cc, &ar], &format!("make sdl2 {}", arch.name()))?;
            run_make(
                &work,
                &["-f", "Makefile.freeos", "install", &shell, &cc, &ar, &install_prefix],
                &format!("make install sdl2 {}", arch.name()),
            )?;
        }
        How::MakePlatform(platform) => {
            // Компилятор передаётся переменной, и это не наша выдумка: именно
            // так кросс-собирают Lua, и написано это в его `doc/readme.html`.
            // Имена инструментов — с приставкой триплета, как у всякого
            // кросс-набора; находит их `make` по PATH.
            //
            // `INSTALL="cp -p"` — вариант, предложенный самим его `Makefile`
            // строкой ниже настроек. `install` на этой машине есть, но он от
            // Git, и права `-m 0755` на файловой системе Windows означают не то
            // же, что в Unix; `cp` честнее.
            let recipe = format!(
                "make -C src {platform} \
                     CC=\"{triple}-cc -std=gnu99\" \
                     AR=\"{triple}-ar rcu\" \
                     RANLIB=\"{triple}-ranlib\""
            );
            run_shell(&work, &recipe, &format!("make {platform} {}", arch.name()))?;
            run_shell(
                &work,
                &format!("make install INSTALL_TOP={prefix} INSTALL=\"cp -p\" INSTALL_EXEC=\"cp -p\" INSTALL_DATA=\"cp -p\""),
                &format!("make install {}", arch.name()),
            )?;
        }
    }

    for name in project.installs {
        let expected = sysroot.join(name);
        if !expected.is_file() {
            bail!(
                "{} собрался, но {} в наборе не появился",
                project.name,
                expected.display()
            );
        }
    }
    let sizes: Vec<String> = project
        .installs
        .iter()
        .map(|name| {
            let size = fs::metadata(sysroot.join(name)).map(|meta| meta.len()).unwrap_or(0);
            format!("{name} {size} байт")
        })
        .collect();
    say!(
        "{} {} для {}: {}, установлен в {}",
        project.name,
        project.version,
        arch.name(),
        sizes.join(", "),
        sysroot.display()
    );
    Ok(())
}

/// Запустить строку в `sh` внутри каталога сборки.
///
/// Через `sh -c`, а не разбором на аргументы: `./configure` — это скрипт, и
/// запустить его напрямую на Windows нечем. Строка при этом наша, а не чужая:
/// подстановок в неё не приходит.
pub(crate) fn run_shell(dir: &Path, script: &str, what: &str) -> Result<()> {
    let sh = find_sh()?;
    let mut cmd = Command::new(sh);
    cmd.current_dir(dir).arg("-c").arg(script);
    with_sdk_path(&mut cmd);
    run(cmd, what)
}

/// `cmake` с генератором Ninja и файлом набора (фаза 70d): исходники в
/// `source`, сборка в `build`.
fn run_cmake(source: &Path, build: &Path, arch: Arch, options: &[&str]) -> Result<()> {
    let toolchain = sdk::cmake_toolchain(arch);
    if !toolchain.is_file() {
        bail!("нет файла набора для CMake {}\nСобрать: cargo xtask sdk", toolchain.display());
    }
    let mut cmd = Command::new(find_cmake()?);
    cmd.arg("-G")
        .arg("Ninja")
        .arg("-S")
        .arg(source)
        .arg("-B")
        .arg(build)
        .arg(format!("-DCMAKE_MAKE_PROGRAM={}", to_posix(&find_ninja()?)))
        .arg(format!("-DCMAKE_TOOLCHAIN_FILE={}", to_posix(&toolchain)))
        .args(options);
    with_sdk_path(&mut cmd);
    run(cmd, &format!("cmake {} {}", source.display(), arch.name()))
}

fn run_ninja(build: &Path, args: &[&str], what: &str) -> Result<()> {
    let mut cmd = Command::new(find_ninja()?);
    cmd.arg("-C").arg(build).args(args);
    with_sdk_path(&mut cmd);
    run(cmd, what)
}

/// Найти `cmake`: winget ставит его машинно, на PATH он может не попасть.
fn find_cmake() -> Result<PathBuf> {
    if let Ok(found) = cbuild::llvm_tool("cmake") {
        return Ok(found);
    }
    let path = Path::new(r"C:\Program Files\CMake\bin\cmake.exe");
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    bail!("не найден cmake: llama.cpp и libc++ собираются им.\nПоставить: winget install --id Kitware.CMake --exact")
}

fn find_ninja() -> Result<PathBuf> {
    if let Ok(found) = cbuild::llvm_tool("ninja") {
        return Ok(found);
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let path = Path::new(&local).join(r"Microsoft\WinGet\Links\ninja.exe");
        if path.is_file() {
            return Ok(path);
        }
    }
    bail!("не найден ninja.\nПоставить: winget install --id Ninja-build.Ninja --exact")
}

fn run_make(dir: &Path, args: &[&str], what: &str) -> Result<()> {
    run_make_keeping(dir, args, None, what)
}

/// `make`, у которого sh из Git не переписывает аргументы с приставками из
/// `keep` (см. [`Autotools::keep_paths`]).
pub(crate) fn run_make_keeping(dir: &Path, args: &[&str], keep: Option<&str>, what: &str) -> Result<()> {
    run_make_with(dir, args, keep, &[], what)
}

/// `make` с переменными окружения сверх обычных: проект, который дописывает
/// `CFLAGS` окружения к своим, получает так ключ, не теряя своих (переменная
/// командной строки `make` заменила бы их целиком).
pub(crate) fn run_make_with(
    dir: &Path,
    args: &[&str],
    keep: Option<&str>,
    env: &[(&str, &str)],
    what: &str,
) -> Result<()> {
    let make = find_make()?;
    let mut cmd = Command::new(make);
    cmd.current_dir(dir).args(args);
    with_sdk_path(&mut cmd);
    if let Some(keep) = keep {
        cmd.env("MSYS2_ARG_CONV_EXCL", keep);
    }
    for (name, value) in env {
        cmd.env(name, value);
    }
    run(cmd, what)
}

/// Дополнить PATH дочернего процесса тем, что ему понадобится.
///
/// Каталог обёрток — **в начало**, и это главное: по нему `configure` найдёт
/// `x86_64-freeos-gcc`. LLVM — потому что обёртка зовёт clang, а он у winget
/// стоит машинно и на PATH пользователя может не появиться до перезахода. `sh`
/// от Git — потому что рецепты `Makefile` это команды оболочки, и `make` без
/// неё падает на первой же.
fn with_sdk_path(cmd: &mut Command) {
    let mut dirs: Vec<PathBuf> = vec![sdk::bin_dir()];
    if let Ok(clang) = cbuild::llvm_tool("clang") {
        if let Some(parent) = clang.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    if let Ok(sh) = find_sh() {
        if let Some(parent) = sh.parent() {
            dirs.push(parent.to_path_buf());
        }
    }
    if let Ok(existing) = std::env::var("PATH") {
        dirs.extend(std::env::split_paths(&existing));
    }
    if let Ok(joined) = std::env::join_paths(dirs) {
        cmd.env("PATH", joined);
    }
    // Набор ищет sysroot относительно себя, и относительный поиск здесь верен.
    // Переменная всё равно ставится: она делает выбор явным в журнале сборки, а
    // при переносе обёрток отдельно от sysroot — единственным работающим.
    cmd.env("FREEOS_SYSROOT", cbuild::sysroot_root());
}

/// Найти `sh`: он приезжает с Git и на PATH у Windows обычно не стоит.
fn find_sh() -> Result<PathBuf> {
    if let Ok(found) = cbuild::llvm_tool("sh") {
        return Ok(found);
    }
    for candidate in [r"C:\Program Files\Git\usr\bin", r"C:\Program Files\Git\bin"] {
        let path = Path::new(candidate).join("sh.exe");
        if path.is_file() {
            return Ok(path);
        }
    }
    bail!(
        "не найден sh: чужой `configure` — это сценарий оболочки.\n\
         Поставить: winget install --id Git.Git --exact"
    )
}

/// Подменить в дереве проекта все `config.sub` нашим (фаза 61).
///
/// `config.sub` — сценарий, который по `--host` называет систему и отказывает
/// незнакомой: `x86_64-freeos` для него «OS 'freeos' not recognized». Файл
/// самостоятельный и обратно совместимый — заменить старый новым было обычным
/// делом, когда появлялась новая архитектура, — поэтому здесь он один на все
/// проекты: `ports/autotools/config.sub`, свежий GNU (из libpng 1.6.43) с
/// единственной дописанной системой, `freeos`. Mono носит свой — в своём
/// патче.
fn replace_config_sub(work: &Path) -> Result<()> {
    let ours = crate::paths::workspace_root().join("ports/autotools/config.sub");
    let mut stack = vec![work.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == "config.sub") {
                fs::copy(&ours, &path).with_context(|| format!("не удалось заменить {}", path.display()))?;
            }
        }
    }
    Ok(())
}

/// Путь к `sh`, пригодный для `SHELL=` у `make`: без пробелов.
///
/// Git стоит в `C:\Program Files`, и короткое имя каталога (`PROGRA~1`) — это
/// тот же путь без пробела; косые — прямые, как их пишет `make`.
pub(crate) fn make_shell() -> Result<String> {
    let sh = find_sh()?;
    let text = sh.to_string_lossy().replace('\\', "/");
    Ok(text.replace("Program Files", "PROGRA~1"))
}

/// Найти `make`.
fn find_make() -> Result<PathBuf> {
    for name in ["make", "mingw32-make", "gmake"] {
        if let Ok(found) = cbuild::llvm_tool(name) {
            return Ok(found);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let path = Path::new(&local).join(r"Microsoft\WinGet\Links\make.exe");
        if path.is_file() {
            return Ok(path);
        }
    }
    bail!(
        "не найден make: чужой проект собирается своей сборочной системой.\n\
         Поставить: winget install --id ezwinports.make --exact"
    )
}

fn run(mut cmd: Command, what: &str) -> Result<()> {
    say!("> {what}");
    let status = cmd
        .status()
        .with_context(|| format!("не удалось запустить: {what}"))?;
    if !status.success() {
        bail!("{what} завершился с ошибкой ({status})");
    }
    Ok(())
}

/// Путь в написании, которое понимает `sh`: с прямыми косыми.
///
/// Обратная косая внутри строки для оболочки — знак экранирования, и
/// `--prefix=E:\build\toolchain` доехал бы до `Makefile` как `E:buildtoolchain`.
/// Ошибка при этом не немедленная: она проявляется на `make install`, который
/// бодро создаёт каталог с этим именем.
pub(crate) fn to_posix(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// Скопировать дерево целиком.
fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), &target).with_context(|| {
                format!("не скопировать {} -> {}", entry.path().display(), target.display())
            })?;
            // The copy keeps the file's time, as `fs::copy` does on Windows
            // anyway: on Linux it would be "now", and autotools projects
            // (expat) would want to regenerate `aclocal.m4` with a tool the
            // machine lacks.
            if let Ok(time) = entry.metadata().and_then(|meta| meta.modified()) {
                let _ = fs::File::options().write(true).open(&target).and_then(|file| file.set_modified(time));
            }
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Путь для оболочки — с прямыми косыми, и это не косметика: см. [`to_posix`].
    #[test]
    fn shell_paths_use_forward_slashes() {
        assert_eq!(to_posix(Path::new(r"E:\a\b")), "E:/a/b");
    }

    /// Хеш архива выписан полностью, а не приставкой: сравнение по приставке
    /// проверяет ровно столько знаков, сколько написано.
    #[test]
    fn digests_are_full_length() {
        for project in &PROJECTS {
            assert_eq!(
                project.sha256.len(),
                64,
                "у {} хеш длиной {} знаков",
                project.name,
                project.sha256.len()
            );
        }
    }
}
