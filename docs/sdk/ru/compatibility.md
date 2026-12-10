# Совместимость

## Что обещает FossAi.Sdk

- В пределах `FossAiRuntime.ApiVersion = 1`: имена и сигнатуры открытых членов `FossAi.*` не меняются (кроме `FossAi.Native`).
- `ApiVersion` растёт при добавлении членов; старые программы собираются и работают. Несовместимое изменение - только под новым именем.
- **Не обещано:** `FossAi.Native.Syscall` (номера вызовов принадлежат ядру) и всё в `FossAi.Internal`.
- Известные ограничения: `TrayIcon.IsSupported` равно `false` (в столе пока нет вызова для значков); `Toast` разрешений не требует;
  указатели в `Syscall.Invoke` передать нельзя (в этой среде у C# нет адресов памяти).

## Что выполняет среда .NET в FossAi

Программу выполняет своя среда FossAi (`/bin/dotnet`), а не .NET от Microsoft. Сборки, собранные обычным .NET SDK, работают без переделки,
если используют то, что среда реализует. Цель: `net10.0` или `net10.0-windows` (WinForms).

Работает (проверяется образцами в дереве FossAi):

- базовая библиотека: строки, числа, `decimal`, даты, коллекции, `Dictionary`/`HashSet`, `PriorityQueue`, LINQ, обобщения, исключения, `async`/`await`, `Task`;
- файлы в собственном каталоге программы;
- WinForms: `Form`, `Button`, `Label`, `TextBox`, `CheckBox`, списки, вкладки, раскладки, `Timer`, рисование `System.Drawing` в `Paint`, клавиатура, `MessageBox`, диалоги открытия и сохранения файла.

Не обещано: родной код (P/Invoke, COM, NuGet-пакеты со своими библиотеками), `System.Reflection.Emit`, WPF/MAUI. Масштабирования по DPI нет:
размеры форм - в пикселях как в коде (шаблон ставит `AutoScaleMode.None`). Сомневаетесь - соберите малый образец и запустите в FossAi.
Сеть и файлы вне каталога программы зависят от `permissions` пакета (`net`, `files`).

Версия среды привязана к образу системы: программа работает там, где есть `/bin/dotnet` (проверка: `pkg list`, `run /bin/dotnet`).

## Windows (отладка)

`FossAiRuntime.IsFossAi == false`; `Toast.Show` пишет в `Debug` и показывает `MessageBox`; `Machine` отдаёт значения Windows;
`CurrentPackage.IsInstalled == false`; `Syscall.Invoke` бросает `PlatformNotSupportedException` (`TryInvoke` возвращает `false`).

## Другие языки

Любой язык с ABI Linux (C, Rust, Go ...) работает в FossAi без SDK; программы Linux, Windows (Wine/Proton) и Java тоже.
Подробнее - в дереве FossAi: `docs/sdk/COMPAT.md`.
