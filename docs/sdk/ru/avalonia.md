# Avalonia, ASP.NET Core и WPF

Язык: [English](../en/avalonia.md) | **Русский**

Новые оконные программы на C# для FossAi пишутся на **Avalonia 11** (кроссплатформенный XAML, MIT), веб-приложения и
службы - на **ASP.NET Core 10** (Kestrel). Обе идут на настоящем .NET 10 - сетевом компоненте FossAi `dotnet`
(CoreCLR; ставится вместе с программой: пакет пишет `requires dotnet`). Старые программы **WPF** работают как
программы Windows через Proton - см. ниже, что проверено.

| Что | Шаблон | Чем запускается |
|---|---|---|
| Окно на Avalonia 11 | `dotnet new fossai-avalonia` | `/bin/dotnet` -> .NET 10 (компонент `dotnet`), платформа `Avalonia.FossAi` |
| Веб-приложение ASP.NET Core | `dotnet new fossai-web` | `/bin/dotnet` -> .NET 10 с ASP.NET Core; по требованию |
| WinForms | `dotnet new fossai-winforms` | `/bin/dotnet` -> .NET 10 компонента `dotnet` (каркас WinForms FossAi), без него - своя среда |
| WPF (готовая программа Windows) | - | Proton + .NET Desktop Runtime в префиксе |

## Avalonia: платформа Avalonia.FossAi

Пакет NuGet `Avalonia.FossAi` (исходники - `tools/fossai-sdk-dotnet/Avalonia.FossAi`) - платформенный слой Avalonia для
стола FossAi. Программа подключает его одной строкой:

```csharp
public static AppBuilder BuildAvaloniaApp() => AppBuilder.Configure<App>()
    .UseFossAiOr(b => b.UsePlatformDetect())   // FossAi, иначе обычная платформа (отладка на Windows)
    .WithInterFont();
```

Что он делает:

- **Окна** - настоящие окна стола FossAi (`SYS_WINOPEN`): заголовок, размер, изменение размера человеком
  (`WIN_RESIZE`), закрытие (с вопросом `Closing`), несколько окон одной программы (до 8), модальные диалоги
  `ShowDialog(owner)` - владелец и модальность стола (`SYS_WINOWNER`, окно посередине владельца), минимальный и
  максимальный размер (`SYS_WINLIMITS`), полный экран, свернуть.
- **Вывод** - Avalonia.Skia рисует прямо в поверхность окна (страницы программы, которые показывает компоновщик), кадр
  уходит на экран `SYS_WINCOMMIT`; копий нет. Формат точек - по `SysInfo` (RGB/BGR).
- **Ввод** - мышь (кнопки, перемещение, захват при перетаскивании, колесо, уход указателя), клавиатура с раскладками
  стола (символ раскладки идёт как ввод текста, сочетания - по латинской букве клавиши: `Ctrl+C` в любой раскладке),
  клавиши-модификаторы, стрелки, F1-F12. IME нет (стол его пока не даёт).
- **Буфер обмена** - общий буфер стола (`SYS_CLIPBOARD`), текст.
- **Курсоры** - формы указателя стола (`SYS_WINCURSOR`): стрелка, текст, рука, перемещение, растяжки, «нельзя», скрыт.
- **Окна выбора файла** - `StorageProvider.OpenFilePickerAsync` / `SaveFilePickerAsync` / `OpenFolderPickerAsync`
  открывают системное окно `/bin/filedlg` (то же, что у Блокнота и WinForms), модальное к окну программы.
- **Масштаб и тема** - масштаб стола из «Параметров» (`RenderScaling`), светлая или тёмная тема стола
  (`RequestedThemeVariant="Default"` следует за ней, смена подхватывается на ходу).
- **Шрифты** - встроенный Inter (`Avalonia.Fonts.Inter`, латиница и кириллица); Skia - сборка без fontconfig
  (`SkiaSharp.NativeAssets.Linux.NoDependencies`, только glibc).
- Всплывающие меню, списки и подсказки рисуются внутри окна (overlay popups).

Чего нет: значка в трее, перетаскивания между программами, своих картинок курсора, IME, нескольких мониторов (один
экран - основной).

### Как это устроено

Программа Avalonia - программа слоя Linux (CoreCLR linux-x64). Родные вызовы окна FossAi ей доступны через шлюз SDK
`/dev/fossai-sdk` (`crates/kernel/src/linux/fossaisdk.rs`, версия 2): `Avalonia.FossAi` зовёт `fossai_syscall` из
`libfossai.so` компонента `dotnet`, а если библиотеки нет - тот же `ioctl` прямо из C#. Шлюз пропускает только
вызовы SDK: окна (права `windows` пакета проверяет ядро), `SysInfo`, буфер обмена, карточки уведомлений.
Окно принадлежит потоку, который его открыл, поэтому все оконные вызовы делает поток интерфейса: диспетчер
`Avalonia.FossAi` сам опрашивает события окон (`SYS_WINEVENT` не ждёт) - каждые 4 мс во время ввода, 16 мс в тишине,
50 мс после 10 секунд покоя; таймер отрисовки тоже идёт на этом потоке.

В простое ничего не висит: Avalonia и Skia - часть пакета программы, закрыли окно - процесса нет.

## ASP.NET Core: шаблон fossai-web

```text
dotnet new fossai-web -n MySite
cd MySite && dotnet build -c Release      # bin\Release\MySite.fpk
```

Получается Kestrel со страницей `wwwroot/index.html` и `GET /api/hello?name=...` (JSON). Адрес - первый аргумент,
`ASPNETCORE_URLS` или `http://0.0.0.0:5080`. Пакет просит `net files` и ставится как обычная программа.

**По умолчанию ничего не запущено.** В «Пуске» - «MySite (запустить сервер)»: он открывает терминал с сервером,
Ctrl+C или закрытие вкладки его останавливает. Нужен сервер с загрузкой системы - добавьте строку
`on /bin/dotnet /opt/mysite/MySite.dll` в «Автозагрузку» (`/etc/autostart`, окно «Автозагрузка»).

## Пакет: runtime = "coreclr"

Шаблоны `fossai-avalonia` и `fossai-web` пишут в `fossai.toml`:

```toml
type = "dotnet"
runtime = "coreclr"   # настоящий .NET 10 компонента dotnet
bin = "MyApp.dll"
```

Упаковщик (`cargo-fossai`) кладёт в пакет **весь** выход сборки (сборки, `*.deps.json`, `*.runtimeconfig.json`,
родные библиотеки NuGet из `runtimes/linux-x64`, `wwwroot`), без символов, документации и родных файлов других систем,
пишет `start=/bin/dotnet /opt/<имя>/<bin>` и `requires dotnet`. `/bin/dotnet` отдаёт такую программу CoreCLR; при
переходе на родной CoreCLR меняется только он, пакеты пересобирать не нужно.

## WPF: через Proton

WPF - только Windows (DirectX, `PresentationCore` на Win32), своей реализации WPF у FossAi нет и не планируется.
Готовую программу WPF можно запустить как программу Windows через Proton:

1. `pkg install proton`.
2. .NET Desktop Runtime в префикс Wine, тихо (установщик Microsoft):
   `wine windowsdesktop-runtime-10.0.16-win-x64.exe /install /quiet /norestart`.
3. `wine MyWpfApp.exe` (или двойной щелчок по `.exe` в «Файлах»).

Что проверено - сценарий `wpf-proton` (`tools/fossai-sdk-dotnet/samples/WpfCheck`): окно WPF на .NET 10.0.16 открывается (программный вывод, render tier 0), кнопка, двусторонняя привязка `TextBox`, выбор строки DataGrid и MessageBox работают (22.12). В QEMU установка .NET Desktop Runtime в новый префикс - около 9 минут, первый запуск программы до окна - около минуты. Ограничения: вывод программы в консоль Wine показывает кириллицу знаками `?`; у MessageBox поверхность больше окна (тёмная полоса); выделенная строка DataGrid почти не видна; повторный запуск установщика в старом префиксе после переустановки Proton не завершился (ROADMAP, «Известные проблемы»).

**Новые программы - на Avalonia**: тот же XAML и MVVM, окна FossAi без Wine, в десятки раз меньше памяти и места.

## Проверка

Сценарии QEMU (`cargo xtask test -r -a x86_64 -s install,<сценарий>`): `avalonia-hello` (окно, кнопка, поле, список,
второе окно, диалог, окно выбора файла, буфер обмена), `avalonia-grid` (DataGrid и элементы ControlCatalog),
`dotnet-templates` (пакеты шаблонов `fossai-avalonia` и `fossai-web`), `wpf-proton`.
