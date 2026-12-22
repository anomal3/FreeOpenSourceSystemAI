//! Набор для сборки: то, чем чужой проект собирается под FreeOS.
//!
//! # Чем набор отличается от того, что было в фазе 45
//!
//! В фазе 45 сборка C существовала как **наша команда**: `cargo xtask cbuild`
//! знала, где лежит libc, какие флаги нужны и в каком порядке звать компоновщик.
//! Этого достаточно ровно для наших программ и ни для чего больше: чужой
//! `./configure` не станет читать наш `xtask`.
//!
//! Набор переносит то же знание в место, куда чужой проект смотрит сам, — в
//! программу по имени `x86_64-freeos-cc`. Отсюда всё остальное:
//!
//! * **sysroot самодостаточен.** До сих пор заголовки брались из двух мест: из
//!   `build/toolchain/sysroot/<арх>/include` (picolibc) и из `libc/freeos` в
//!   репозитории. Второе — наше дерево, и чужому проекту его знать неоткуда.
//!   Теперь всё, что нужно для сборки, лежит под sysroot: заголовки, `libc.a`,
//!   `libfreeos.a`, `crt0.o`, компоновочный сценарий.
//! * **Обёртки лежат в `bin` рядом.** Обёртка ищет sysroot **относительно
//!   себя** — поэтому набор можно перенести целиком, и он не сломается.
//! * **Результат кладётся в `.fpk`.** Тем же контейнером, что и всё остальное
//!   (фаза 31): набор — это такой же продукт сборки, как система, и раздаётся
//!   он так же.
//!
//! # Чего набор не делает и делать не будет
//!
//! Компилятор в него не входит. clang — чужая программа весом в гигабайт, она
//! ставится один раз своим установщиком, и складывать её копию в наш пакет
//! значило бы раздавать чужой бинарник под своим именем. Набор — это цель
//! сборки: заголовки, библиотеки, правила и обёртка, которая всё это знает.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use fpk::Kind;
use fpk::build::{Builder, Entry};

use crate::arch::Arch;
use crate::{cbuild, paths};

/// Корень набора: `bin` с обёртками и `sysroot` с целями.
pub fn root() -> PathBuf {
    paths::workspace_root().join("build/toolchain")
}

/// Каталог с обёртками.
pub fn bin_dir() -> PathBuf {
    root().join("bin")
}

/// Инструменты, которые набор выставляет наружу.
///
/// Список не произволен: это ровно те имена, которые чужой `configure`
/// подставляет к триплету, когда ему сказали `--host=x86_64-freeos`. Не найдя
/// `x86_64-freeos-ar`, autoconf молча берёт хостовый `ar` — и собирает архив
/// формата хоста, который наш компоновщик не прочтёт.
pub const TOOLS: [&str; 13] = [
    "cc", "gcc", "c++", "g++", "clang++", "ar", "ranlib", "nm", "strip", "objcopy", "objdump", "ld",
    "pkg-config",
];

/// Полный путь к обёртке набора для этой цели.
pub fn tool_path(arch: Arch, tool: &str) -> PathBuf {
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    bin_dir().join(format!(
        "{}-freeos-{tool}{suffix}",
        cbuild::c_target(arch).sdk_triple().trim_end_matches("-freeos")
    ))
}

/// Собрать и установить набор целиком.
///
/// Порядок шагов существенен только в одном месте: обёртка обязана появиться
/// **после** sysroot, иначе первая же попытка ею собрать упрётся в отсутствие
/// заголовков и объяснит это как поломку набора.
pub fn install() -> Result<()> {
    // picolibc и вспомогательные подпрограммы компилятора — основание, на
    // котором всё стоит. Если их нет, `toolchain` скажет об этом внятно и
    // назовёт команду.
    cbuild::toolchain()?;

    for arch in Arch::ALL {
        populate_sysroot(arch)?;
    }
    build_wrappers()?;
    for arch in Arch::ALL {
        write_cmake_toolchain(arch)?;
    }
    say!("набор установлен: {}", root().display());
    say!("проверить: {} --version", tool_path(Arch::X86_64, "cc").display());
    Ok(())
}

/// Доложить в sysroot всё, чего picolibc туда не кладёт.
///
/// Копии, а не ссылки: sysroot обязан пережить перенос на другую машину, а
/// ссылка на `libc/freeos/freeos-syscall.h` в нашем дереве верна ровно до
/// первого `git clone` в другой каталог.
fn populate_sysroot(arch: Arch) -> Result<()> {
    let sysroot = cbuild::sysroot(arch);
    let include = sysroot.join("include");
    let lib = sysroot.join("lib");
    if !include.join("stdio.h").is_file() {
        bail!(
            "picolibc не установлена в {}\nСобрать: cargo xtask toolchain",
            sysroot.display()
        );
    }
    fs::create_dir_all(&lib)?;

    // Заголовок с номерами вызовов. Он нужен не для того, чтобы чужой проект им
    // пользовался, — почти никто не будет, — а для того, чтобы им пользовался
    // **наш слой ОС** и всякий, кому понадобится позвать систему напрямую.
    copy(&cbuild::syscall_header(), &include.join("freeos-syscall.h"))?;
    // Потоки POSIX (фаза 57): у picolibc своего `pthread.h` нет, а чужой
    // `configure` ищет его первым делом, решая, собирать ли себя с потоками.
    copy(&cbuild::libc_dir().join("freeos/pthread.h"), &include.join("pthread.h"))?;
    // Заголовки POSIX, которых нет у picolibc (фаза 58), — каталогом, с
    // подкаталогами (`sys/`, `netinet/`).
    copy_tree(&cbuild::libc_dir().join("freeos/include"), &include)?;

    // Компоновочный сценарий. Тот же, что у программ на Rust, и это не
    // экономия: раскладка задана требованиями ядра — адрес 512 ГиБ, страницы,
    // разведённые по правам, — и второй сценарий разъехался бы с первым молча.
    let script = paths::workspace_root().join("crates/user-progs/user.ld");
    copy(&script, &lib.join("freeos.ld"))?;
    // Тот же сценарий для программ на C++ (фаза 70d) — с таблицами раскрутки.
    fs::write(lib.join("freeos-cxx.ld"), cxx_script(&fs::read_to_string(&script)?)?)?;

    // Пустой `libpthread.a`, как у musl: потоки — в libc и `libfreeos.a`, а
    // `-lpthread` просят и чужие `Makefile`, и сами объектники libunwind и
    // libc++abi (`#pragma comment(lib, "pthread")`, фаза 70d) — без архива
    // с этим именем компоновщик отказывает.
    fs::write(lib.join("libpthread.a"), b"!<arch>\n")?;

    // Вспомогательные подпрограммы компилятора: деление `__int128`, программная
    // плавающая точка, `memcpy` там, где компилятор решил позвать его сам.
    copy(&cbuild::builtins(arch), &lib.join("libclang_rt.builtins.a"))?;

    // Стартовый код и слой ОС. Собираются здесь, а не берутся из `cbuild`,
    // потому что попадают они в **разные** места: `crt0.o` компоновщик обязан
    // получить отдельным файлом и первым, а `syscalls.o` живёт в архиве, откуда
    // берётся только то, что понадобилось.
    let work = root().join("sdk").join(arch.name());
    fs::create_dir_all(&work)?;
    let includes = vec![include.clone(), cbuild::libc_dir().join("freeos")];

    // `crt0.o` — это `crt0.c` и вход позиционно-независимой программы
    // (`start-<арх>.s`), склеенные в один объектник: компоновщику чужого
    // проекта отдаётся ровно один стартовый файл, и так он получает оба.
    let crt0_c = work.join("crt0-c.o");
    cbuild::compile(
        arch,
        &cbuild::libc_dir().join("freeos/crt0.c"),
        &crt0_c,
        &includes,
    )?;
    let start = work.join("start.o");
    cbuild::assemble(arch, &cbuild::start_source(arch), &start)?;
    let crt0 = work.join("crt0.o");
    let status = Command::new(cbuild::llvm_tool("ld.lld")?)
        .arg("-r")
        .arg(&crt0_c)
        .arg(&start)
        .arg("-o")
        .arg(&crt0)
        .status()?;
    if !status.success() {
        bail!("ld.lld -r не склеил crt0.o: {status}");
    }
    copy(&crt0, &lib.join("crt0.o"))?;

    let syscalls = work.join("syscalls.o");
    cbuild::compile(
        arch,
        &cbuild::libc_dir().join("freeos/syscalls.c"),
        &syscalls,
        &includes,
    )?;
    // Потоки и TLS (фаза 57). Отдельным объектником в том же архиве: его
    // вытягивает `crt0.o` (`freeos_threads_start`), а вместе с ним приходят
    // блокировки, которых многопоточная picolibc ждёт от системы. Без него
    // первый же чужой `configure` не собрал ни одной программы:
    // «undefined symbol: freeos_threads_start» (Mono, 27.09.2026).
    let threads = work.join("threads.o");
    cbuild::compile(
        arch,
        &cbuild::libc_dir().join("freeos/threads.c"),
        &threads,
        &includes,
    )?;
    // Слой POSIX для чужих сред (фаза 58): семафоры, `dlopen` отказом,
    // журнал, сокеты, разбор адресов.
    let posix = work.join("posix.o");
    cbuild::compile(arch, &cbuild::libc_dir().join("freeos/posix.c"), &posix, &includes)?;
    // Каталоги, текущий каталог, дескрипторы (фаза 58b).
    let files = work.join("files.o");
    cbuild::compile(arch, &cbuild::libc_dir().join("freeos/files.c"), &files, &includes)?;
    // Окна рабочего стола (фаза 62): `<freeos/window.h>` — их зовёт драйвер
    // WinForms Mono.
    let window = work.join("window.o");
    cbuild::compile(arch, &cbuild::libc_dir().join("freeos/window.c"), &window, &includes)?;
    // Сокеты BSD, имена хостов и служб (фаза 65b).
    let socket = work.join("socket.o");
    cbuild::compile(arch, &cbuild::libc_dir().join("freeos/socket.c"), &socket, &includes)?;
    // Куча — dlmalloc (фаза 70e): picolibc обнуляет каждый блок и не отдаёт
    // память назад; см. `libc/freeos/malloc.c`.
    let malloc = work.join("malloc.o");
    cbuild::compile(arch, &cbuild::libc_dir().join("freeos/malloc.c"), &malloc, &includes)?;
    // posix_spawn, waitpid/wait4 поверх SYS_SPAWN/SYS_WAIT (21.12): ими
    // запускает компоновщик родной clang (ports/llvm). См. `libc/freeos/spawn.c`.
    let spawn = work.join("spawn.o");
    cbuild::compile(arch, &cbuild::libc_dir().join("freeos/spawn.c"), &spawn, &includes)?;
    let archive = lib.join("libfreeos.a");
    // Архив пересоздаётся, а не дополняется: `llvm-ar r` в существующий файл
    // оставил бы там объектник от прошлой архитектуры, если каталог когда-то
    // был переиспользован. Ошибка выглядела бы как «неверный формат файла» на
    // компоновке.
    let _ = fs::remove_file(&archive);
    let ar = cbuild::llvm_tool("llvm-ar")?;
    let status = Command::new(&ar)
        .arg("rcs")
        .arg(&archive)
        .arg(&syscalls)
        .arg(&threads)
        .arg(&posix)
        .arg(&files)
        .arg(&window)
        .arg(&socket)
        .arg(&malloc)
        .arg(&spawn)
        .status()
        .with_context(|| format!("не удалось запустить {}", ar.display()))?;
    if !status.success() {
        bail!("llvm-ar не собрал {} ({status})", archive.display());
    }

    say!("sysroot {}: {}", arch.name(), sysroot.display());
    Ok(())
}

/// Файл набора для CMake (фаза 70d): `cmake -DCMAKE_TOOLCHAIN_FILE=<он>`.
pub fn cmake_toolchain(arch: Arch) -> PathBuf {
    root().join(format!("{}-freeos.cmake", arch.name()))
}

/// Написать файл набора для CMake — то, что для `configure` делают имена
/// обёрток с приставкой триплета. Система — `Generic` (CMake не знает нашей
/// и без собственного модуля платформы ответил бы предупреждением): без
/// разделяемых библиотек, программы без расширения, архивы `lib*.a`. Чем
/// отличить нас, проекту скажет `FOSSAI`. Библиотеки и заголовки CMake ищет
/// только в sysroot: найденный `zlib.h` хоста собрал бы чужое.
fn write_cmake_toolchain(arch: Arch) -> Result<()> {
    let path = |tool: &str| tool_path(arch, tool).display().to_string().replace('\\', "/");
    let sysroot = cbuild::sysroot(arch).display().to_string().replace('\\', "/");
    let text = format!(
        "# Набор FossAi для CMake ({arch}). Пишет `cargo xtask sdk`; правки затрутся.\n\
         set(CMAKE_SYSTEM_NAME Generic)\n\
         set(CMAKE_SYSTEM_PROCESSOR {arch})\n\
         set(FOSSAI TRUE)\n\
         set(CMAKE_C_COMPILER \"{cc}\")\n\
         set(CMAKE_CXX_COMPILER \"{cxx}\")\n\
         set(CMAKE_ASM_COMPILER \"{cc}\")\n\
         set(CMAKE_AR \"{ar}\")\n\
         set(CMAKE_RANLIB \"{ranlib}\")\n\
         set(CMAKE_FIND_ROOT_PATH \"{sysroot}\")\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_PROGRAM NEVER)\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_LIBRARY ONLY)\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_INCLUDE ONLY)\n\
         set(CMAKE_FIND_ROOT_PATH_MODE_PACKAGE ONLY)\n",
        arch = arch.name(),
        cc = path("cc"),
        cxx = path("c++"),
        ar = path("ar"),
        ranlib = path("ranlib"),
    );
    fs::write(cmake_toolchain(arch), text)?;
    Ok(())
}

/// Сценарий компоновки программы на C++ (фаза 70d): `user.ld`, в котором
/// таблицы раскрутки стека не выброшены, а лежат в сегменте только для чтения.
///
/// Исключение C++ без них не летит: `__cxa_throw` зовёт libunwind, а та ищет
/// запись функции через `.eh_frame_hdr` (его строит `--eh-frame-hdr`) по
/// границам `__eh_frame_hdr_start`/`__eh_frame_start` — так libunwind
/// работает без динамического компоновщика (`LIBUNWIND_IS_BAREMETAL`).
/// `.gcc_except_table` — таблицы `catch` функций; без имени в сценарии она
/// была бы «сиротой». Программам на C и Rust таблицы не нужны, и выбрасывать
/// их из всех ради C++ незачем, отсюда второй сценарий — но выведенный из
/// первого, а не переписанный рядом: раскладка у них обязана совпадать.
fn cxx_script(base: &str) -> Result<String> {
    let text = base.replace("\r\n", "\n");
    let discard = "        *(.eh_frame)\n        *(.eh_frame_hdr)\n";
    let anchor = "    . = ALIGN(0x1000);\n    .data ALIGN(0x1000)";
    if !text.contains(discard) || !text.contains(anchor) {
        bail!("user.ld изменился: не найдено, куда положить таблицы раскрутки C++");
    }
    let tables = "    /* Таблицы раскрутки стека для исключений C++ (фаза 70d). */\n\
                  \x20   .eh_frame_hdr : {\n\
                  \x20       PROVIDE_HIDDEN(__eh_frame_hdr_start = .);\n\
                  \x20       KEEP(*(.eh_frame_hdr))\n\
                  \x20       PROVIDE_HIDDEN(__eh_frame_hdr_end = .);\n\
                  \x20   }\n\
                  \x20   .eh_frame : {\n\
                  \x20       PROVIDE_HIDDEN(__eh_frame_start = .);\n\
                  \x20       KEEP(*(.eh_frame))\n\
                  \x20       PROVIDE_HIDDEN(__eh_frame_end = .);\n\
                  \x20   }\n\
                  \x20   .gcc_except_table : { *(.gcc_except_table .gcc_except_table.*) }\n\n";
    Ok(text.replace(discard, "").replacen(anchor, &format!("{tables}{anchor}"), 1))
}

/// Собрать обёртку и разложить её под всеми именами, которых ждёт `configure`.
///
/// Копии, а не символические ссылки, и это осознанно: на Windows ссылка требует
/// прав администратора или режима разработчика, и набор, который у половины
/// машин «не ставится», хуже набора, который весит на пару мегабайт больше.
/// Обёртка узнаёт себя по имени файла, поэтому копии ведут себя по-разному.
fn build_wrappers() -> Result<()> {
    let status = Command::new(cargo())
        .current_dir(paths::workspace_root())
        .args(["build", "--release", "-p", "freeos-cc", "--bin", "freeos-cc"])
        .status()
        .context("не удалось запустить cargo для сборки обёртки")?;
    if !status.success() {
        bail!("обёртка компилятора не собралась ({status})");
    }
    let suffix = if cfg!(windows) { ".exe" } else { "" };
    let built = paths::target_dir()
        .join("release")
        .join(format!("freeos-cc{suffix}"));
    if !built.is_file() {
        bail!("cargo собрал обёртку, но её нет по пути {}", built.display());
    }

    let bin = bin_dir();
    fs::create_dir_all(&bin)?;
    let mut count = 0;
    for arch in Arch::ALL {
        for tool in TOOLS {
            copy(&built, &tool_path(arch, tool))?;
            count += 1;
        }
    }
    say!("обёртки: {count} шт. в {}", bin.display());
    Ok(())
}

/// Чем звать cargo. Переменная — потому что нас самих запустил он же.
fn cargo() -> PathBuf {
    std::env::var_os("CARGO")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("cargo"))
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::copy(from, to)
        .with_context(|| format!("не удалось скопировать {} -> {}", from.display(), to.display()))?;
    Ok(())
}

/// Собрать пакет с набором для одной цели.
///
/// # Что в него входит и почему именно это
///
/// Заголовки и библиотеки — всё, чем собирается программа, и ничего сверх.
/// Компилятора нет ([см. заголовок модуля](self)); обёртки тоже нет, и это
/// отдельное решение: она — программа **хоста**, собранная под Windows или
/// Linux, а пакет ставится в FreeOS. Класть в пакет для целевой системы
/// исполняемый файл чужой платформы — самый дешёвый способ получить пакет,
/// который ставится и не работает.
///
/// Пакет отвечает на другой вопрос: «чем собирать программы **для** этой
/// системы, если набор надо перенести». Распакованный, он даёт готовый sysroot.
pub fn build_package(arch: Arch) -> Result<crate::package::Package> {
    let sysroot = cbuild::sysroot(arch);
    if !sysroot.join("lib/crt0.o").is_file() {
        bail!(
            "набор не установлен для {}\nСобрать: cargo xtask sdk",
            arch.name()
        );
    }

    let name = format!("freeos-sdk-{}", arch.name());
    let version = crate::version::VERSION;
    let mut builder = Builder::new(Kind::Package, &name, version);
    builder.field(
        "summary",
        "Headers, libraries and link script for building C programs for FossAi",
    );

    let mut files = 0usize;
    let mut bytes = 0usize;
    for (dir, prefix, mode) in [
        (sysroot.join("include"), "usr/include", 0o644),
        (sysroot.join("lib"), "usr/lib", 0o644),
    ] {
        for (relative, data) in collect(&dir)? {
            bytes += data.len();
            files += 1;
            builder.file(&Entry {
                path: format!("{prefix}/{relative}"),
                mode,
                uid: 0,
                gid: 0,
                data,
            });
        }
    }

    let file_name = format!("{name}-{version}.fpk");
    let dir = paths::work_dir().join("pkg");
    fs::create_dir_all(&dir)?;
    let path = dir.join(&file_name);
    let packed = builder.finish();
    fs::write(&path, &packed)?;
    say!(
        "пакет набора: {} ({files} файлов, {bytes} байт исходно, {} в контейнере)",
        path.display(),
        packed.len()
    );
    Ok(crate::package::Package { file_name, path })
}

/// Прочитать дерево целиком: относительный путь и содержимое.
///
/// Пути внутри пакета всегда через `/`, независимо от того, на чём его собрали:
/// разделитель Windows внутри контейнера превратился бы в файл с обратной
/// косой в имени, и заметили бы это только в целевой системе.
fn collect(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    let mut stack = vec![(dir.to_path_buf(), String::new())];
    while let Some((current, prefix)) = stack.pop() {
        let entries = fs::read_dir(&current)
            .with_context(|| format!("не прочитать каталог {}", current.display()))?;
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_dir() {
                stack.push((entry.path(), relative));
            } else if kind.is_file() {
                out.push((relative, fs::read(entry.path())?));
            }
        }
    }
    // Порядок обхода каталога — дело файловой системы, а пакет обязан
    // собираться побайтно одинаково: иначе два прогона дают разные контрольные
    // суммы, и обновление видит изменение там, где его не было.
    out.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Имя обёртки собирается из триплета набора, а не пишется руками.
    #[test]
    fn wrapper_names_follow_the_triple() {
        let path = tool_path(Arch::X86_64, "cc");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with("x86_64-freeos-cc"),
            "обёртку назвали {name}, а `configure` ищет x86_64-freeos-cc"
        );
        let arm = tool_path(Arch::Aarch64, "ar");
        assert!(
            arm.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("aarch64-freeos-ar")
        );
    }

    /// Обёртка выставляется под всеми именами, которые autoconf ищет по
    /// триплету. Пропущенное имя означает молча взятый инструмент хоста.
    #[test]
    fn autoconf_tool_names_are_all_present() {
        for expected in ["cc", "ar", "ranlib", "nm", "strip", "ld"] {
            assert!(
                TOOLS.contains(&expected),
                "`{expected}` не выставлен: autoconf возьмёт хостовый"
            );
        }
    }

    /// Сценарий C++ выводится из `user.ld`: таблицы раскрутки не выброшены и
    /// лежат до сегмента данных, остальное — то же самое.
    #[test]
    fn cxx_script_keeps_unwind_tables() {
        let base = include_str!("../../crates/user-progs/user.ld");
        let cxx = cxx_script(base).expect("сценарий C++");
        assert!(!cxx.contains("        *(.eh_frame)\n        *(.eh_frame_hdr)\n"));
        let tables = cxx.find("__eh_frame_hdr_start").expect("границы таблиц");
        assert!(tables < cxx.find(".data ALIGN(0x1000)").unwrap());
        assert!(cxx.contains("__stack_chk_guard") && cxx.contains(".init_array"));
    }
}

/// Скопировать дерево заголовков: файлы — с заменой, каталоги — создавая.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) -> Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            copy(&entry.path(), &target)?;
        }
    }
    Ok(())
}
