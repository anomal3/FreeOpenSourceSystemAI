# Совместимость

## Что обещает FossAi.Sdk

- В пределах `FossAiRuntime.ApiVersion = 2` (FossAi.Sdk 1.1.0; всё из 1.0 на месте): имена и сигнатуры открытых членов `FossAi.*` не меняются (кроме `FossAi.Native`).
- `ApiVersion` растёт при добавлении членов; старые программы собираются и работают. Несовместимое изменение - только под новым именем.
- **Не обещано:** `FossAi.Native.Syscall` (номера вызовов принадлежат ядру) и всё в `FossAi.Internal`.
- Известные ограничения: `TrayIcon.IsSupported` равно `false` (в столе пока нет вызова для значков); `Toast` разрешений не требует;
  указатели в `Syscall.Invoke` передать нельзя на `dotnet-lite` (в этой среде у C# нет адресов памяти); на настоящем .NET
  `Syscall.Invoke` пропускает только вызовы шлюза SDK (уведомление, строка о системе, буфер обмена).

## Что выполняет среда .NET в FossAi

В FossAi две среды и одна команда `dotnet`:

- **Настоящий .NET 10** - сетевые компоненты `dotnet` (среда и ASP.NET Core 10.0.16, ставится из «Параметров» или
  установщиком) и `dotnet-sdk` (SDK 10.0.405). Это официальный .NET от Microsoft для Linux x64: работает всё - потоки,
  сеть и `HttpClient`, ASP.NET Core (Kestrel), JIT, P/Invoke, NuGet-пакеты с родными библиотеками
  (`runtimes/linux-x64/native`), `System.Reflection.Emit`, ICU; с `dotnet-sdk` - `dotnet new`, `dotnet run`, `dotnet build`
  в терминале FossAi. Цель - `net10.0`. FossAi.Sdk 1.1.0 на нём ходит в ядро через `libfossai.so` (P/Invoke),
  `FossAiRuntime.Kind == CoreClr`. Окон WinForms у него пока нет.
- **Своя среда `dotnet-lite`** - малая среда FossAi в образе; на ней идут программы WinForms (`net10.0-windows`)
  и всё, когда компонентов нет. Новых возможностей у неё не будет. Ниже - что она умеет.

Компонент стоит - `dotnet X.dll` идёт на настоящем .NET, кроме сборок WinForms; всегда своя среда - `dotnet-lite X.dll`.
Пакетам ничего менять не нужно: `start=/bin/dotnet X.dll` работает на обеих.

Своя среда (`dotnet-lite`) - не .NET от Microsoft. Сборки, собранные обычным .NET SDK, работают без переделки,
если используют то, что среда реализует. Цель: `net10.0` или `net10.0-windows` (WinForms).

Работает (проверяется образцами в дереве FossAi):

- базовая библиотека: строки, числа, `decimal`, даты, коллекции, `Dictionary`/`HashSet`, `PriorityQueue`, LINQ, обобщения, исключения, `async`/`await`, `Task`;
- файлы в собственном каталоге программы;
- WinForms: `Form`, `Button`, `Label`, `TextBox`, `CheckBox`, списки, вкладки, раскладки, `Timer`, рисование `System.Drawing` в `Paint`, клавиатура, `MessageBox`, диалоги открытия и сохранения файла.

Не обещано на `dotnet-lite` (есть на настоящем .NET): родной код (P/Invoke, NuGet-пакеты со своими библиотеками), `System.Reflection.Emit`; нигде: COM, WPF/MAUI. Масштабирования по DPI нет:
размеры форм - в пикселях как в коде (шаблон ставит `AutoScaleMode.None`). Сомневаетесь - соберите малый образец и запустите в FossAi.
Сеть и файлы вне каталога программы зависят от `permissions` пакета (`net`, `files`).

Версия среды привязана к образу системы: программа работает там, где есть `/bin/dotnet` (проверка: `pkg list`, `run /bin/dotnet`).

## Windows (отладка)

`FossAiRuntime.IsFossAi == false`; `Toast.Show` пишет в `Debug` и показывает `MessageBox`; `Machine` отдаёт значения Windows;
`CurrentPackage.IsInstalled == false`; `Syscall.Invoke` бросает `PlatformNotSupportedException` (`TryInvoke` возвращает `false`).

## Другие языки

Любой язык с ABI Linux (C, Rust, Go ...) работает в FossAi без SDK; программы Linux, Windows (Wine/Proton) и Java тоже.
Подробнее - в дереве FossAi: `docs/sdk/COMPAT.md`.
