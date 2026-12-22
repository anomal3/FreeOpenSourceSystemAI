# FossAi.Sdk для C#

Пакет NuGet `FossAi.Sdk` даёт программам на C# доступ к возможностям ОС - так же, как `DllImport`
даёт доступ к системным DLL в Windows. Исходники: [`tools/fossai-sdk-dotnet/FossAi.Sdk`](../../tools/fossai-sdk-dotnet/FossAi.Sdk).
Цель сборки - `net10.0`, тот же, что у программ FossAi. Подсказки IntelliSense есть у каждого открытого члена на английском (`///` в исходниках) и на русском
(`doc/ru/FossAi.Sdk.xml`); для сторонних разработчиков есть установщик без дерева FossAi - [docs/sdk/ru](ru/README.md).

## Две среды: настоящий .NET 10 и `dotnet-lite` (21.12; родной CoreCLR - с 22.12)

| | Настоящий .NET 10 (CoreCLR) | `dotnet-lite` (своя среда) |
|---|---|---|
| Откуда | сетевые компоненты `dotnet` (10.0.16: .NET + ASP.NET Core, родной, 102 МиБ), `dotnet-icu` (данные ICU 72, 30 МиБ), `dotnet-linux` (мост, 139 МиБ) и `dotnet-sdk` (10.0.405, 615 МиБ) | в образе (`/bin/dotnet-lite`, 0,8 МБ) |
| Что умеет | всё .NET 10: потоки, сеть, Kestrel/ASP.NET, JIT, P/Invoke, `Reflection.Emit`, ICU (с `dotnet-icu`), `Process.Start`, `FileSystemWatcher`, SQLite; с SDK - `dotnet new/run/build` в системе | базовая библиотека и WinForms из [`tools/dotnet`](../../tools/dotnet) (заморожена: новых возможностей не будет) |
| Как идёт | **родной CoreCLR FossAi** (`/opt/dotnet/dotnet`, [план](../DOTNET_NATIVE_PLAN.md)) - одна программа без слоя Linux; SDK и программы с `.so` Linux - мост `dotnet-linux` (официальный linux-x64 через слой Linux) | интерпретатор IL `crates/clr-vm` |
| Окна | WinForms FossAi (каркас `Microsoft.WindowsDesktop.App` в пакете `dotnet`, с 22.12 - ниже) и Avalonia ([Avalonia.FossAi](avalonia.md)) через libfossai | WinForms (по `--lite`) |

Команда одна - `dotnet` (`/bin/dotnet`): стоит компонент `dotnet` - всё (с 22.12 и сборки WinForms), запускает родной `/opt/dotnet/dotnet` прямо (без bash и корня Debian),
`/bin/dotnet` ждёт его и выходит с его кодом. Программа, у которой рядом лежат родные библиотеки Linux (`*.so`,
кроме `libe_sqlite3.so` - SQLite есть в самом `dotnet`), уходит на мост `dotnet-linux`, если он стоит
(`/opt/dotnet-linux/share/fossai/from-native.sh <каталог> <аргументы>`), иначе - подсказка поставить его.
`dotnet new`, `dotnet run`, `dotnet build` - с компонентом `dotnet-sdk` (на мосте `dotnet-linux`). Без
компонентов `dotnet X.dll` - своя среда, а `dotnet new` подсказывает поставить компонент.
Всегда своя среда: `dotnet-lite X.dll` или `dotnet --lite X.dll`. Поэтому пакеты `.fpk` со `start=/bin/dotnet X.dll`
работают на обеих средах и переживут переход на родной CoreCLR без пересборки.

Настоящий .NET в простое ничего не держит в памяти: ни службы, ни посредника - процесс есть, только пока
идёт программа. Сборки - [`xtask/src/dotnet.rs`](../../xtask/src/dotnet.rs) (`cargo xtask thirdparty -a x86_64
--only dotnet`; родной `dotnet` - [`ports/dotnet-native`](../../ports/dotnet-native), версии и SHA-512 архивов -
из `releases.json` Microsoft), право пакетов - `windows files net jit` (JIT - по пути `/opt/dotnet/dotnet`,
программам `.fpk` своё `jit` не нужно). Глобализация - ICU 72.1 в программе, данные - пакет `dotnet-icu`
(без него - инвариантная, как `InvariantGlobalization`); TLS - OpenSSL 3.5 в программе, корни - Mozilla из
пакета и `/etc/ca.pem` машины.

Чем родной `dotnet` отличается от Linux (подробно - [план](../DOTNET_NATIVE_PLAN.md), «Известные пределы»):
`Process.Start` - строка запуска до 255 байт, ребёнку не передаются окружение и `WorkingDirectory`, его поток
ошибок идёт в журнал системы; `/proc` нет (`Process.GetProcesses`, `WorkingSet`); IPv6 нет; нативные пакеты
NuGet - только SQLite (остальные - мост `dotnet-linux`); `DllImport("libc")` - список частых функций libc.

## WinForms на CoreCLR (22.12)

Наш WinForms и `System.Drawing` (бывшая часть corelib своей среды) перенесены на настоящий .NET:
[`tools/dotnet-winforms`](../../tools/dotnet-winforms) - сборка `System.Windows.Forms` поверх BCL net10.0 и
фасады `System.Drawing.Common`, `System.Windows.Forms.Primitives` (`[TypeForwardedTo]`). Они лежат в пакете `dotnet`
(и в мосте `dotnet-linux`) подменным каркасом `shared/Microsoft.WindowsDesktop.App/10.0.16` - с именами, версиями
10.0.0.0 и открытыми ключами сборок Microsoft (публичная подпись), поэтому программа `net10.0-windows`
(`UseWindowsForms`), собранная обычным SDK на Windows, запускается **без пересборки**: `dotnet X.dll` ->
родной CoreCLR (хост добавляет каркас в TPA по `X.runtimeconfig.json`) или мост (hostfxr находит каркас сам).
Пакет `dotnet` без каркаса (старый) - WinForms по-прежнему у `dotnet-lite`. Сборка - `crate::winforms_core`
(`xtask/src/winforms_core.rs`, `dotnet build` хоста при сборке пакета), около 0,3 МиБ.

* **Окна, ввод, буфер, окно выбора файла** - вызовы FossAi через `Gate` (libfossai внутри родного `dotnet` или
  `libfossai.so` моста, иначе `ioctl` шлюза) - те же файлы `Interop/*.cs`, что у Avalonia.FossAi (ссылками);
  «Открыть»/«Сохранить» - `/bin/filedlg` через `posix_spawn`. Журнал - те же строки, что у своей среды
  (`dotnet: window 'X' opened, WxH`), плюс `dotnet: WinForms on CoreCLR ...` при первом окне.
* **Рисование и текст - на C#, без SkiaSharp**: растеризатор - перенос `crates/raster` (те же правила точки,
  смешивания, градиентов и перьев GDI+, снятые пробами на Windows), шрифты - перенос `crates/ttf` (TrueType
  системы `/usr/share/fonts/fossai`: Inter для Segoe UI/Arial/Tahoma, JetBrains Mono для Consolas/Courier,
  DejaVu - запасной; жирный синтетический, курсива нет). Почему так: у родных программ нет загрузчика `.so`,
  SkiaSharp/HarfBuzz пришлось бы вкомпоновывать в `dotnet` (+10 МиБ C++ и своя сборка), а мост нужен был бы
  каждой WinForms-программе; свой код на C# идёт одинаково на родном и на мосте, и текст выходит тем же
  шрифтом, что у стола. Кегль - настоящий (`Font("Segoe UI", 14)` - 14 пунктов), не растянутый растр.
* **Масштаб стола (DPI)**: `Application.SetHighDpiMode(SystemAware/PerMonitor*)` (его зовёт
  `ApplicationConfiguration.Initialize`) - `DeviceDpi` = 96 x масштаб, шрифты растут, формы с `AutoScaleMode.Dpi`
  (`AutoScaleDimensions` - DPI дизайнера) или `Font` (средний знак шрифта дизайнера, 7 x 15 у Segoe UI 9 pt)
  увеличиваются при показе, как у WinForms; `None` - размеры из кода, текст крупнее (как на Windows). Без
  `SetHighDpiMode` (`DpiUnaware`) программа живёт в 96 dpi, а окно больше в «масштаб» раз - всё рисуется сразу в
  точках экрана, чётко. Шаблон `fossai-winforms` - `AutoScaleMode.Dpi`.
* **Проверка без стола** (Windows): `FOSSAI_WINFORMS_HEADLESS=<каталог>` - окна в памяти, кадры PNG,
  `FOSSAI_WINFORMS_SCRIPT="wait 300; click 50 20; type abc; shot имя; close"`, `FOSSAI_WINFORMS_SCALE=1.5`,
  `FOSSAI_WINFORMS_DPI=aware|unaware`, `FOSSAI_WINFORMS_FONTS=<каталоги шрифтов>`. Образцы `tools/dotnet/samples`
  (`form winforms controls lists dialogs layout choices tabs keys drawing`) с `self-test` печатают то же, что под
  настоящим WinForms Windows. Сценарий стенда - `winforms-coreclr`.
* Чего нет: всё, чего не было в WinForms своей среды (список - [COMPAT.md](COMPAT.md)); событий изменения размера
  окна человеком и колеса мыши (как у своей среды), курсива, кернинга, сложной вёрстки текста (RTL, лигатуры).

## Установка

`tools\fossai-templates\install.cmd` собирает пакет (`dotnet pack`) в `%USERPROFILE%\.fossai\nuget`,
регистрирует источник (`dotnet nuget add source ... -n FossAi`, если его ещё нет) и ставит шаблоны.
Проект из шаблона `fossai-winforms` уже содержит `<PackageReference Include="FossAi.Sdk" Version="1.*" />`;
в свой проект: `dotnet add package FossAi.Sdk`. Сборка кладёт `FossAi.Sdk.dll` рядом с программой,
`cargo fossai pack --from` берёт все соседние `.dll` - они попадают в `.fpk` (`/opt/<имя>/`).

## Пространства имён

| Пространство | Что даёт |
|---|---|
| `FossAi` | `FossAiRuntime.IsFossAi`, `FossAiRuntime.Kind` (`None`/`Lite`/`CoreClr`, с 1.1.0), `FossAiRuntime.ApiVersion` (сейчас 2) |
| `FossAi.Notifications` | `Toast.Show(title, text)` - карточка в правом нижнем углу стола |
| `FossAi.Shell` | `TrayIcon` - **заглушка**: `TrayIcon.IsSupported == false`, пока в столе нет вызова |
| `FossAi.SystemInfo` | `Machine.OsName/OsVersion/Architecture/MachineName/UserName` |
| `FossAi.Packages` | `CurrentPackage.Name/Version/IsInstalled/HasPermission("net")` |
| `FossAi.Native` | `Syscall.Invoke(номер, a0, a1, a2)` / `TryInvoke` - сырой вызов ядра |

```csharp
using FossAi.Notifications;
using FossAi.SystemInfo;
using FossAi.Packages;

Toast.Show("Готово", $"{Machine.OsName} {Machine.OsVersion} ({Machine.Architecture})");
if (CurrentPackage.HasPermission("net")) { /* показать «Обновить» */ }
```

## На Windows (Visual Studio)

Ничего не падает: `IsFossAi == false`, `Toast.Show` пишет в `Debug` и показывает `MessageBox`
(по имени, через отражение), `Machine` отдаёт значения Windows, `CurrentPackage.IsInstalled == false`,
`Syscall.Invoke` бросает `PlatformNotSupportedException` (`TryInvoke` отвечает `false`).

## Как работает связь с ядром

**На настоящем .NET (FossAi.Sdk 1.1.0)** - P/Invoke: `FossAi.Internal.NativeMethods` (`[LibraryImport("fossai")]`).
На родном CoreCLR (компонент `dotnet`, 22.12) libfossai - **внутри программы** `dotnet`
([`ports/dotnet-native/compat/src/fossai.c`](../../ports/dotnet-native/compat/src/fossai.c)): хост разрешает
`DllImport("fossai")` своей таблицей, вызов ядра - прямо, пропускаются те же номера, что у шлюза ниже
(`fossai_gate_version` = 2 - с окнами; окна проверяют право `windows` пакета). На мосте `dotnet-linux` (слой
Linux) - библиотека `libfossai.so`, она
зовёт `libfossai.so` компонента `dotnet-linux` ([`libc/linux/libfossai.c`](../../libc/linux/libfossai.c): `fossai_is_host`,
`fossai_notify`, `fossai_systext`, `fossai_syscall`, `fossai_api_version`, `fossai_gate_version`). Процесс слоя Linux
родной вызов FossAi сделать не может, поэтому библиотека открывает шлюз SDK `/dev/fossai-sdk`
([`linux/fossaisdk.rs`](../../crates/kernel/src/linux/fossaisdk.rs)) и шлёт `ioctl FOSSAI_SDK_CALL` (`_IOWR('S', 1,
{u64 номер; u64 арг[3]; i64 ответ})`, версия шлюза - `_IO('S', 2)`). Шлюз узкий: пропускает только вызовы из
`user::syscall::sdk_gateway` (`SYS_NOTIFY`, `SYS_SYSTEXT`, `SYS_CLIPBOARD`; окна - для процессов с правом `windows`),
остальное - `EPERM` (`Syscall.Invoke` бросает `UnauthorizedAccessException`). Адреса в аргументах - адреса самого
процесса, их проверяет код родного вызова. C# на обоих путях один и тот же. Какая среда исполняет программу, SDK узнаёт сам (`FossAiRuntime.Kind`): сначала `InternalCall`
своей среды, затем `fossai_is_host`; на Windows обе пробы отказывают, и члены - заглушки.

**На своей среде (`dotnet-lite`)** - как раньше:

1. Методы SDK, которые делает ОС, объявлены в `FossAi.Internal.Interop` как
   `[MethodImpl(MethodImplOptions.InternalCall)] static extern`. На Windows у них реализации нет,
   потому каждый вызов закрыт `FossAiRuntime.IsFossAi` (она пробует `Interop.IsHost()` в `try`).
2. Своя среда (`crates/clr-vm`) связывает `InternalCall` **любой** сборки по полному имени с типами
   параметров: `FossAi.Internal.Interop::Notify(string,string)` - в таблице
   [`natives.rs`](../../crates/clr-vm/src/natives.rs) (`TABLE`, варианты `Native::Sdk*`), тем же способом,
   что члены corelib (`System.Clock::Sleep`). Отдельного механизма `DllImport` в `clr-vm` нет - нативные
   библиотеки не грузятся.
3. Реализация - в трейте `Host` (`crates/clr-vm/src/lib.rs`: `is_fossai`, `notify`, `system_text`,
   `raw_syscall`); `/bin/dotnet` (`crates/user-progs/src/bin/dotnet.rs`) отвечает через `user_progs`
   системными вызовами.
4. Новые вызовы ядра (`crates/user-abi`): `SYS_NOTIFY = 103` (`заголовок\nтекст` -> номер карточки; её
   рисует `ui/appnote.rs`, та же карточка, что у программ Linux через `/dev/fossai-notify`) и
   `SYS_SYSTEXT = 104` (ключ -> строка: версия, архитектура, имя компьютера, пользователь). Ими же
   пользуется Rust-SDK (`fossai_sdk::notify::post`, `system::os_version` и др.).
5. Библиотеки программы: среда раньше знала две сборки (corelib и программу). С 10.12 `/bin/dotnet`
   находит ссылки программы на несистемные сборки (`FossAi.Sdk`), читает `<имя>.dll` рядом с ней
   и подключает их (`Vm::add_library`, `clr_vm::assembly_references`); типы, которых нет в corelib, ищутся
   в них по имени. Так в пакете `.fpk` работает любая библиотека на IL, не только SDK.
6. Mono в системе нет с 21.12: программы .NET Framework 4.x - через Proton (wine-mono в префиксе) или пересборка под net10.0, см. [COMPAT.md](COMPAT.md).

Добавить свой метод: объявить `extern` с `InternalCall` в `Interop`, добавить строку в `TABLE` и ветку в
`natives::call`, метод в `Host`.

## Что стабильно

- Стабильно в пределах `ApiVersion = 2` (1.1.0; всё из 1.0.0 на месте): имена и сигнатуры открытых членов `FossAi.*` (кроме `Native`).
- Нестабильно: `FossAi.Native.Syscall` (номера и смысл принадлежат ядру), всё в `FossAi.Internal`.
- Известные ограничения: значка в трее нет; `Toast` не требует разрешений; в шапке карточки - имя
  программы (имя главной сборки); указатели в `Syscall.Invoke` передать нельзя - у C# нет адресов памяти.
- Проверка: сценарий `sdk-dotnet` (`cargo xtask test -r -a x86_64 -s install,sdk-dotnet`, пакет из
  `build/sdk-test/SdkDemo`: `dotnet new fossai-winforms -n SdkDemo`, `dotnet build -c Release`).
