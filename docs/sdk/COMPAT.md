# Совместимость

## Что стабильно

- **`fossai-sdk` (`API_VERSION`)**. Имена и смысл публичных функций, типов и вариантов
  `Error` из модулей `app`, `ui`, `input`, `notify`, `tray`, `dialog`, `fs`, `permissions`,
  `system`, `prelude`, макрос `entry!`. Перечисления помечены `#[non_exhaustive]`: ветку
  `_ =>` держите всегда.
- **Формат `.fpk`** (`fpk::FORMAT_VERSION = 1`): система отказывает на любой другой версии.
- **Договор ядра** ([ABI.md](../ABI.md), `user_abi::ABI_VERSION`): номер вызова не
  переиспользуется, поля в середину структур не вставляются, младшая половина версии растёт
  при добавлении, старшая - при смене смысла.

## Что не обещано

- `fossai_sdk::raw` (`user_progs`, `user_abi`, `mini_ui` напрямую) - меняется вместе с системой.
- Внешний вид и размеры шрифтов `ui` - следуют теме системы.
- Всё, что отвечает `Error::Unsupported` в версии 1 (системное уведомление, трей, диалог
  разрешений): сигнатуры окончательны, поведение появится позже.

## Как растёт `API_VERSION`

- Добавили функцию, тип, вариант перечисления - `API_VERSION` + 1; старые программы
  собираются и работают как раньше.
- Изменили поведение так, что старая программа сломалась бы, - так нельзя: делается новая
  функция рядом, старая остаётся (при необходимости помечается `#[deprecated]`).
- Несовместимое изменение - только новым именем крейта (`fossai-sdk2`) и новой старшей
  версией; прежний крейт продолжает собираться.
- Программа может спросить `system::api_version()` системы, на которой работает, и
  отключить то, чего ещё нет. Собранный `.fpk` привязан к `ABI_VERSION` ядра: система,
  которая старее по младшей половине, может не иметь вызова, нужного программе.

## Программы Linux (любой язык)

Обычные программы не обязаны использовать SDK: слой Linux ядра (`crates/kernel/src/linux`)
выполняет статические и динамические ELF Linux x86-64 без пересборки (Debian-корень в
`/opt/debian`, Wine/Proton, Chromium, Java, Node.js). Для такой программы стабилен **ABI Linux**:
системные вызовы, `/proc` и `/dev` в объёме, который реализован. Своё (системные
карточки уведомлений, значок в трее) Linux-программы получают стандартными средствами:
`org.freedesktop.Notifications` на сеансовой шине отвечает служба `fossai-portal`.
Права пакета (`permissions=`) действуют и на них (`jit` нужен Java/V8).

## Программы на Си

Родной ABI ядра доступен из Си через `crates/freeos-cc` (`cargo xtask sdk` собирает
обёртки `<арх>-freeos-cc` и sysroot с picolibc). Шаблона `cargo fossai new --lang c`
в версии 1 нет; пример - `libc/examples`. Готовый `.elf` упаковывается так же:
положите его в `fossai.toml` как `bin` готового ELF или соберите `.fpk` через `pkg`-совместимый писатель.

## Программы на C# (.NET)

Две среды, одна команда `dotnet` (`start=/bin/dotnet X.dll` в пакете), подробности - [DOTNET.md](DOTNET.md):

- **Настоящий .NET 10** (с 21.12; сетевые компоненты `dotnet` - среда и ASP.NET Core 10.0.16 - и `dotnet-sdk` -
  SDK 10.0.405): официальный CoreCLR linux-x64 через слой Linux, как Node.js и Java. Работает всё .NET 10 -
  потоки (`Thread`, `Parallel`, `Task`), сокеты и `HttpClient` по HTTPS, ASP.NET Core на Kestrel, JIT,
  P/Invoke к библиотекам Linux (libc, OpenSSL, `libfossai.so` FossAi.Sdk), NuGet-пакеты со своими библиотеками
  (`runtimes/linux-x64/native`, например `Microsoft.Data.Sqlite`), `System.Reflection.Emit`, ICU; с `dotnet-sdk` -
  `dotnet new`, `dotnet run`, `dotnet build` прямо в системе. Цель - `net10.0` (переносимая сборка или
  `-r linux-x64`). Сценарии `dotnet-core-console`, `dotnet-aspnet`, `dotnet-sdk-new`. Окна - Avalonia и
  (с 22.12) WinForms: сборки `net10.0-windows` (`UseWindowsForms`) идут на нём же через каркас
  `Microsoft.WindowsDesktop.App` FossAi в пакете `dotnet` - тот же WinForms, что у своей среды (состав ниже), но
  на настоящей BCL, со шрифтами TrueType в настоящем кегле и масштабом стола (`DeviceDpi`, `AutoScaleMode.Dpi`/`Font`),
  подробно - [DOTNET.md](DOTNET.md), «WinForms на CoreCLR».
- **Своя среда `dotnet-lite`** (заморожена; `dotnet --lite`, а WinForms - и когда пакета `dotnet` нет) - для WinForms и малых программ:

  (`runtime = "clr"`, `crates/clr-vm`, `crates/clr-meta`): сборки, собранные обычным
  .NET SDK, выполняются без переделки. Цель - `net10.0` или `net10.0-windows`; для окон -
  `UseWindowsForms`. Рабочий состав - образцы [`tools/dotnet/samples`](../../tools/dotnet/samples)
  (каждый проверяется `cargo xtask clr-check` против настоящего dotnet и сценарием `dotnet`):
  базовая библиотека (строки, числа, `decimal`, даты, коллекции, `Dictionary`/`HashSet`,
  `PriorityQueue`, LINQ, обобщения, исключения, `async`/`await`, `Task`), файлы в своём каталоге
  (`files`), WinForms: форма, `Button`, `Label`, `TextBox`, `CheckBox`, списки, вкладки,
  раскладки, `Timer`, рисование `System.Drawing` в `Paint`, клавиатура, `MessageBox`,
  диалоги открытия и сохранения файла (`winforms`, `controls`, `layout`, `tabs`, `dialogs`,
  `filedialogs`, `drawing`, `keys`).
  Чего образцы не покрывают, того не обещано: родной код (P/Invoke, COM, NuGet-пакеты со своими
  библиотеками), `System.Reflection.Emit`, WPF/MAUI. Масштабирования по DPI у среды нет: размеры
  форм - в пикселях как в коде (шаблон ставит `AutoScaleMode.None`). Сомневаетесь - соберите малый
  образец и запустите.
  Сеть и файлы вне каталога программы идут через `permissions` пакета (`net`, `files`).
- **Программы .NET Framework 4.x** (`.exe` под `net20`...`net48`). Mono в системе больше нет
  (21.12; `runtime = "mono"` у `cargo fossai` - ошибка с подсказкой). Есть два пути:
  пересоберите программу под `net10.0`/`net10.0-windows` (своя среда выше), или запускайте
  `.exe` как программу Windows через Proton (`pkg install proton`, двойной щелчок по `.exe`,
  в терминале `wine программа.exe`). Пакет Proton не везёт wine-mono: поставьте его в префикс
  сами (`wine msiexec /i wine-mono-<версия>-x86.msi`, файл - с
  [dl.winehq.org/wine/wine-mono](https://dl.winehq.org/wine/wine-mono/)); как только в
  префиксе есть `C:\windows\mono`, `fossai-proton` включает `mscoree`, и программы .NET
  Framework идут через wine-mono.

Версия среды привязана к образу системы: сборка для своей среды работает на той системе,
где есть `/bin/dotnet` (проверить: `pkg list`, `run /bin/dotnet`).

