# Родной .NET (CoreCLR) для FossAi — путь 2

Цель: настоящий CoreCLR из исходников `dotnet/runtime` (MIT) — **родная
программа FossAi** `/opt/dotnet/dotnet` (компонент `dotnet`), без слоя Linux.
По решению владельца (21.12) это основной .NET системы; путь 1 (официальный
linux-x64 CoreCLR через слой Linux) с 22.12 — узкий мост `dotnet-linux` только
для SDK и программ с `.so` Linux; свой CLR (`crates/clr-vm`) заморожен как
`dotnet-lite` (WinForms).

Выпуск закреплён тем же, что у пути 1: **v10.0.16**
(`e90aefe1c96f1632dd6892fb72fc179ef60d64a6`, `ports/dotnet-native/version.sh`).

**Состояние (22.12):** этап 1 пройден — сценарий `dotnet-native-hello` зелёный:
hello, RyuJIT, try/catch/finally, `NullReferenceException` из SIGSEGV,
`DivideByZeroException`, generics/LINQ, GC (16 сборок, 31 МиБ), 4 потока,
`Task.WhenAll`/`Parallel.For`, файлы (кириллица), трасса стека.
Этап 2 (22.12, [roadmap 22.12](roadmap/2026-12-22.md)): приостановка потоков
GC сигналом (`SYS_SIGCTL`, поток в цикле без вызовов), `sigaltstack`
(«Stack overflow.»), `dup()` стандартных потоков, сокеты на порту событий
`poll` (HttpClient по HTTP, TcpListener), **TLS/криптография на OpenSSL 3.5**
(HTTPS, SHA-256), **ASP.NET Core/Kestrel** — сценарии `dotnet-native-net`,
`dotnet-native-aspnet`.
Этап 3 — **замена моста** (22.12, [roadmap 22.12](roadmap/2026-12-22.md),
раздел «этап 3»): компонент `dotnet` (`/opt/dotnet`) — родная программа;
ICU 72 статически + данные пакетом `dotnet-icu`; inotify поверх `SYS_FSWATCH`;
`Process.Start` через `SYS_LAUNCH`; libfossai, libc и e_sqlite3 — таблицами
DllImport в программе (FossAi.Sdk, окна Avalonia.FossAi, CoreCheck пути 1
целиком); `/bin/dotnet` запускает её без bash. На мосте `dotnet-linux` остались
SDK и программы с `.so` Linux (Avalonia — `libSkiaSharp.so`).

## Выбранный путь: «Linux с libc FossAi» (как linux-musl)

Два варианта:

1. **Своя целевая ОС в сборке CoreCLR** (`TARGET_OS=fossai`, как FreeBSD,
   illumos, Haiku): свой ряд `#if` во всём PAL, `System.Native`, GC, minipal,
   libunwind, свои ответы в `configure.cmake`, свой RID и **своя сборка
   управляемой части** (CoreLib собирается под ОС). Сотни мест, и каждый новый
   выпуск dotnet/runtime их ломает.
2. **Цель Linux, но libc — наша** (как `linux-musl`): CoreCLR уже умеет
   Linux без glibc; ядро FossAi уже отдаёт родным программам Linux-подобные
   вещи (siginfo и ucontext раскладки Linux для отказов процессора, ELF TLS
   через `%fs`, futex, mmap/mprotect, RWX по праву пакета `jit`).

Выбран **второй**: `CLR_CMAKE_TARGET_OS=linux` + `CLR_CMAKE_TARGET_LINUX_MUSL=1`
+ свой флаг `CLR_CMAKE_TARGET_FOSSAI=1` для немногих мест, где FossAi не
Linux. Компилятор — clang с флагами `freeos-cc` (`ports/dotnet-native/bin/fossai-clang`):
`__linux__` снят, `__freeos__` объявлен, поэтому в исходниках CoreCLR ветки
`defined(__linux__)` дополнены `|| defined(__freeos__)` (механически, ~25 файлов).
Управляемая часть (System.Private.CoreLib и все библиотеки) — **официальная
linux-x64 того же выпуска** (`Microsoft.NETCore.App.Runtime.linux-x64.10.0.16`
с nuget.org): CoreLib собран для `TARGET_UNIX`/`TARGET_LINUX`, и родной CoreCLR,
собранный как Linux из того же коммита, исполняет его без пересборки (проверено:
и с R2R-кодом CoreLib, и с `DOTNET_ReadyToRun=0`). Своей сборки managed-части
(arcade, SDK) не нужно — это и решило выбор.

Правки dotnet/runtime: **один патч** `patches/0001-fossai.patch` (36 файлов,
+153/−50): ветки `__freeos__`, отключённые на FossAi части и семь мест поведения
(ниже). Остальное — заголовки и заглушки порта `compat/` (свои файлы).

### Динамического загрузчика нет — всё в одной программе

У родных программ FossAi нет загрузчика `.so` (`libc/freeos/include/dlfcn.h`:
`dlopen` — только имена из таблицы экспортов программы). Поэтому схема — как у
`singlefilehost` dotnet/runtime: `coreclr_static` (VM + RyuJIT `clrjit_static`
+ GC + PAL + libunwind) + `gcinfo` + `System.Native-Static` +
`System.IO.Compression.Native-Static` (zlib-ng) + хост `host/main.cpp`
компонуются **статически в одну программу**: `dotnet` — 9,1 МиБ без
отладочных символов. `DllImport` разрешается `PINVOKE_OVERRIDE` хоста таблицей,
собранной в программу (`SystemResolveDllImport` из `System.Native/entrypoints.c`);
QCall — внутри CoreCLR.

## Что в CoreCLR платформенно-зависимо и что дала FossAi

| Что | Нужно CoreCLR | У FossAi | Решение |
|---|---|---|---|
| PAL (`src/coreclr/pal`) | POSIX + Linux-ветки | picolibc + `libc/freeos` | ветка Linux, заголовки-заглушки `compat/include` |
| Потоки | pthread, `thread_local`, `pthread_getattr_np` | `threads.c`, ELF TLS | как есть; стек потока ≤ 8 МиБ (`MAX_STACK`) |
| Главный поток | ≥ 1,5 МиБ стека сразу (`ENSURE_PRIMARY_STACK_SIZE`) | стек меньше и не растёт | хост исполняет всё в своём потоке на 8 МиБ |
| Семафоры (приостановка потоков PAL) | POSIX `sem_*` | `posix.c` | `HAS_POSIX_SEMAPHORES` |
| Сигналы (активация, маски) | `pthread_kill`, `pthread_sigmask`, `sigaction` | `SYS_SIGCTL` (22.12) | таблица/маска/запасной стек программ Linux; номера picolibc ↔ Linux в libc |
| Память | mmap(PROT_NONE)+mprotect, `MAP_FIXED` поверх своего для «decommit» | ленивые области | `MAP_FIXED` поверх своей памяти — **в libc** (22.12) |
| Код JIT | RWX (двойного отображения нет) | RWX по праву пакета `jit` | `mmap` RWX безымянной памяти — решает ядро (**libc**, 22.12); пакет просит `jit` |
| Размер памяти | `sysconf(_SC_PHYS_PAGES)` | отдавал **байты** | исправлено в **libc** (22.12): страницы |
| Резерв кучи GC | max(2×память, 256 ГиБ) | окно ~250 ГиБ (половина — куча libc) | хост: `System.GC.RegionRange` = 4×память, 8–128 ГиБ |
| Двойное отображение (W^X) | memfd_create | нет | ENOSYS → CoreCLR берёт RWX |
| Аппаратные исключения (null → SIGSEGV) | `sigaction` SA_SIGINFO, ucontext Linux, возврат | есть (`posix.c`, ради SpiderMonkey) | работает; `SI_USER` Linux = 0 (правка PAL) |
| sigaltstack | переполнение стека | `SIGCTL_ALTSTACK` (22.12) | `HAVE_SIGALTSTACK`: «Stack overflow.» и трасса |
| Приостановка потоков для GC (`pthread_kill`, активация) | асинхронный сигнал потоку | `SIGCTL_THREAD` (22.12): доставка на тике таймера | сигнал активации `SIGUSR1`; поток в цикле без вызовов останавливается за миллисекунды |
| membarrier | FlushProcessWriteBuffers | нет | запасной путь: mprotect страницы-помощника (mlock у libc — отказ, PAL его не требует на FossAi) |
| Раскрутка native (libunwind dotnet/runtime) | `dl_iterate_phdr`, `<elf.h>`, `<link.h>` | нет | `compat/src/dl.c`: один модуль по символам `freeos-cxx.ld` |
| `dladdr`, `/proc/self/exe` | путь своего модуля | нет | хост сообщает путь (`fossai_set_exe_path`) |
| `__tls_get_addr` (JIT-вставки thread static) | у динамических программ | статика | оптимизация выключена (`threadstatics.cpp`) |
| GS-печенье в `.rodata` (VirtualProtect) | mprotect страницы образа | ядро не перепрашивает файл-страницы (EFAULT) | печенье постоянное (`ceemain.cpp`) |
| `dup(0..2)` (Console, PAL std handles) | новый дескриптор | с 22.12 — копия `Slot::Std` со своим номером | работает; запасные ветки патча (держать сам поток) остались на старое ядро |
| Отображение PE-секций `MAP_FIXED` из файла | mmap файла по адресу | `EINVAL` | CoreCLR сам падает на «плоскую» раскладку (чтение) — работает |
| EventSource Linux (LTTng, `EventSource_GetClrConfig`) | FEATURE_EVENTSOURCE_XPLAT | выключено | хост: `EventSource.IsSupported=false` |
| ICU (System.Globalization.Native) | libicu | нет | **ICU 72.1 статически** (`icu.sh`, `--disable-renaming`, `U_PLATFORM` Linux), `STATIC_ICU`; данные `icudt72l.dat` — пакет `dotnet-icu`, хост отображает файл (`mmap` только чтение, правка `pal_icushim_static.c`); нет пакета — инвариантная (22.12) |
| OpenSSL (Crypto.Native) | libssl/libcrypto | нет | **OpenSSL 3.5.10 статически** (`openssl.sh`), Crypto.Native в программе (22.12); Net.Security.Native (GSSAPI) — нет |
| Сокеты, epoll | epoll/kqueue | сокеты BSD, `poll` | порт событий на `poll` с фронтом как у EPOLLET (`compat/src/sockport.c`, 22.12) |
| `MSG_PEEK` (чтение нуля байт) | recv | `SOCKCTL_PEEK` (22.12) | — |
| `/dev/urandom` (minipal) | файл | нет | `getentropy` (ветка `__freeos__` в `random.c`) |
| inotify | Linux | `SYS_FSWATCH` (не ждёт) | `compat/src/fossai.c`: очередь ядра + ждущий `read` на `poll` и своём канале, `IN_IGNORED` после `rm_watch`, 0 без наблюдений (22.12) |
| fork/execve (Process.Start) | Linux | `SYS_LAUNCH` (каналы stdin/stdout), `SYS_WAIT` | ветка `__freeos__` `pal_process.c` → `fossai_fork_and_exec`: строка запуска ≤ 255 байт, `#!` разбирается сам; конец ребёнка — `SYS_WAIT` в потоке и SIGCHLD себе; `Kill` — `SYS_KILL`; окружение и рабочий каталог ребёнку не передаются, его stderr — в журнал (22.12) |
| DllImport в libfossai, libc, e_sqlite3 | `.so` | загрузчика нет | таблицы в программе: `FossaiResolveDllImport`, `LibcResolveDllImport` (`compat/src/fossai.c`), `SqliteResolveDllImport` (порождается `sqlite.sh`, SQLite 3.50.4) (22.12) |
| mntent, statfs, waitid | Linux | нет | честные отказы (`compat/src/*.c`) |

### Чего не хватило libc FossAi

Компоновка полной программы после заголовков-заглушек споткнулась только о
**шесть** функций POSIX: `mkdtemp`, `mkdirat`, `getgroups`, `seteuid`,
`mkfifo`, `mknod` — с 22.12 они в `libc/freeos` (`files.c`, `posix.c`),
`compat/src/posix.c` удалён.
Linux-специфичное (`syscall`, `inotify_*`, `statfs`, `waitid`, `setmntent`,
`dl_iterate_phdr`, `dladdr`, `pthread_setname_np`) — там же, в `compat/src/`.

Исправлено в `libc/freeos` (22.12), узко:
* `syscalls.c`: `mmap(MAP_FIXED|MAP_ANONYMOUS)` поверх своей же безымянной
  памяти снимает её и выдаёт тот же адрес (так GC и PAL списывают память;
  раньше — `EINVAL`);
* `syscalls.c`: безымянная `mmap` «на запись и исполнение» больше не
  отказывается в libc — решает ядро (с правом `jit` — память кода, без него
  `mprotect` отказывает тем же `EACCES`); файлы — по-прежнему `EACCES`;
* `posix.c`: `sysconf(_SC_PHYS_PAGES/_SC_AVPHYS_PAGES)` — страницы, а не байты.

Ядро на этапе 1 не правилось. Этап 2 (22.12): `SYS_SIGCTL` (сигналы родной
программы: обработчики, маска, `sigaltstack`, сигнал потоку), `dup()`
стандартных потоков, `SOCKCTL_PEEK`. Осталось: `mprotect` своих файловых
страниц образа (копия при записи) — GS-печенье.

## Проба `dotnet --probe`

`dotnet --probe` печатает, что libc и ядро отвечают на вызовы, на которые
опирается CoreCLR (dup стандартных потоков, mmap/mprotect PROT_NONE/RW/RWX,
MAP_FIXED, SIGSEGV с возвратом, часы, sysconf). `dotnet --trace app.dll`
печатает время старта, каждый P/Invoke и каждый отказ mmap/mprotect с адресом
вызова (`compat/src/trace.c`, `--wrap`); `--env NAME=VALUE` — переменные
`DOTNET_*` без `env` оболочки.

## Сборка

```
docker build -t fossai-coreclr-builder ports/dotnet-native/builder
docker run -d --name fossai-coreclr -v E:\BlueGit\FreeOpenSourseSystemAI:/work -v fossai-coreclr:/src fossai-coreclr-builder sleep infinity
docker exec fossai-coreclr sh /work/ports/dotnet-native/fetch.sh     # исходники v10.0.16 + пакет linux-x64
docker exec fossai-coreclr sh /work/ports/dotnet-native/build.sh all # OpenSSL, ICU, SQLite, патч, cmake, ninja, раскладка
cargo xtask test -a x86_64 -s dotnet-native-hello                    # пакет и проверка в QEMU
```

* `cargo xtask sdk` перед сборкой — libc с правками выше;
* исходники и объектные файлы — в томе Docker `fossai-coreclr` (`/src`, ~6 ГиБ),
  на E: только итог `build/dotnet-native/root` (68 МиБ: `dotnet` 9,1 МиБ +
  управляемые сборки 59 МиБ); полная сборка ~15–20 мин, перекомпоновка — минута;
* правки dotnet/runtime — `patches/0001-fossai.patch` (`build.sh save-patch` пишет
  его из дерева; на чистом дереве `build.sh configure` его накладывает);
* набор: `cmake/freeos-linux.cmake`, ответы `try_run` — `cmake/tryrun-freeos.cmake`;
* пакет `dotnet` (`dotnet-10.fpk`, `cargo xtask thirdparty -a x86_64 --only dotnet`;
  с 22.12 — компонент `dotnet`, 102 МиБ раскладки: `dotnet` 17,7 МиБ с
  OpenSSL, ICU и SQLite, NETCore.App, AspNetCore.App, корни Mozilla
  `ssl/cert.pem`; права `windows files net jit`), данные ICU `dotnet-icu`
  (`dotnet-icu-72.fpk`, 30 МиБ) — `xtask/src/dotnet.rs`, `xtask/src/dotnet_native.rs`;
  проверки `tools/dotnet-native-tests/NativeCheck` и `AspCheck` пути 1;
* OpenSSL — `openssl.sh`, ICU — `icu.sh`, SQLite — `sqlite.sh` (их вызывает
  `build.sh all`), тома `/src/openssl`, `/src/icu`, `/src/sqlite`; данные ICU —
  `build/dotnet-native/icu/icudt72l.dat`.

## Замеры (QEMU, отладочное ядро, 4 vCPU, 2 ГиБ)

* `coreclr_initialize` — 0,6 с; hello целиком (с JIT Console) — 3,6 с;
* память: hello — 10 253 страницы (40 МиБ), все проверки NativeCheck — 14 786
  страниц (58 МиБ) по счёту ядра при выходе;
* в простое — ничего: ни службы, ни процесса, ни байта (принцип малых машин).

## Как родной `dotnet` заменил путь 1 (22.12)

* `/opt/dotnet/dotnet` — родная программа (компонент `dotnet`),
  `shared/Microsoft.NETCore.App/10.0.16` и `shared/Microsoft.AspNetCore.App/10.0.16`
  — те же управляемые сборки, что у пути 1;
* `/bin/dotnet` оболочки (`dotnet X.dll` из вкладки и со стола) запускает её
  прямо — без `/opt/debian/bin/bash` и корня Debian; WinForms — `dotnet-lite`;
* libfossai (FossAi.Sdk, Avalonia.FossAi) — **в** программе: хост разрешает
  `DllImport("fossai")`/`"libfossai"` таблицей (`compat/src/fossai.c`), вызов
  ядра — прямо, номера — те же, что пропускает шлюз `/dev/fossai-sdk`
  (`fossai_gate_version` = 2: окна); FossAi.Sdk и Avalonia.FossAi — без правок
  управляемого кода;
* `DllImport("libc")`/`"libc.so.6"` — таблица функций libc программы
  (`getpid`, `open`, `ioctl`, `pipe2`, `posix_spawn` с `dup2` на 0/1...);
* e_sqlite3 (Microsoft.Data.Sqlite) — SQLite в программе; прочие нативные
  пакеты NuGet — мост `dotnet-linux` (`/bin/dotnet` видит `.so` рядом с
  программой и отдаёт её мосту, если он стоит);
* `runtimeconfig.json` приложения: каркас ASP.NET и `configProperties`
  (настройки хоста не перекрываются); `dotnet exec app.dll` — как у hostfxr.

## Этапы (сделано: 1, 2, 4, 5, 6, 7)

1. **hello** — готово (22.12), сценарий `dotnet-native-hello`.
2. Исключения и потоки под нагрузкой: **приостановка потоков для GC** —
   асинхронный сигнал потоку в ядре (кадр как у отказов) — иначе поток в долгом
   цикле без вызовов задержит сборку; `sigaltstack` для переполнения стека —
   **готово (22.12)**, `dotnet-native-hello` (`gcloop`, `overflow`).
3. JIT: tiered compilation и OSR с PGO (сейчас `TieredPGO=false`), цена
   RWX-страниц; сравнение времени с путём 1.
4. Сокеты (`SocketAsyncEngine` на `poll`), `HttpClient` по HTTP, TLS
   (OpenSSL 3.5) — **готово (22.12)**, `dotnet-native-net`; FileSystemWatcher
   (inotify поверх `SYS_FSWATCH`), `Process.Start` (`SYS_LAUNCH`), `CoreCheck`
   пути 1 на родном — **готово (22.12, этап 3)**, `dotnet-core-console`.
5. ICU: ICU4C 72.1 статически, данные `icudt72l.dat` необязательным пакетом
   `dotnet-icu`, `STATIC_ICU` + `GlobalizationNative_LoadICUData` из хоста —
   **готово (22.12)**.
6. ASP.NET Core (Kestrel): `Microsoft.AspNetCore.App` в пакете, хост читает
   `runtimeconfig.json` — **готово (22.12)**, `dotnet-native-aspnet`; запуск
   сервера по требованию — отдельная задача.
7. Замена пути 1: пакет `dotnet` из родной программы; `libfossai` внутри —
   **готово (22.12)**. Осталось на мосте `dotnet-linux`: SDK (MSBuild, Roslyn)
   и программы с `.so` Linux — см. «Известные пределы».

## Известные пределы

* GS-печенье постоянное.
* EventSource выключен; без пакета `dotnet-icu` — инвариантная глобализация.
* Нет `/proc` (`Environment.WorkingSet` = 0, `Process.GetProcesses`,
  `DriveInfo` — урезаны); IPv6 нет (ядро; Kestrel `localhost` — только
  127.0.0.1) — не делалось.
* `Process.Start`: строка запуска ≤ 255 байт и 32 слова, без кавычки внутри
  слова; окружение (`StartInfo.Environment`) и `WorkingDirectory` ребёнку не
  передаются (их нет у `SYS_LAUNCH`), поток ошибок ребёнка — в журнал
  системы (канал `RedirectStandardError` сразу пуст).
* Нативные пакеты NuGet: в программе только e_sqlite3; прочие `.so` (SkiaSharp
  у Avalonia, HarfBuzzSharp...) — мост `dotnet-linux` (`/bin/dotnet` отдаёт
  такие программы ему сам).
* SDK (`dotnet new/build/run`) — на мосте: MSBuild и Roslyn запускают
  дочерние процессы с окружением и рабочим каталогом и общаются по сокетам
  `AF_UNIX` (именованные каналы .NET), а у родных программ нет ни того, ни
  другого; `dotnet run` запускает apphost — программу Linux.
* Только x86-64 (aarch64 — тот же путь, после x86-64).
