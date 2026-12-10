# FossAi.Sdk

SDK для программ на C#, которые работают в FossAi (своя среда .NET, `/bin/dotnet`).

- `FossAi` - `FossAiRuntime.IsFossAi`, `FossAiRuntime.ApiVersion`;
- `FossAi.Notifications` - `Toast.Show(title, text)`;
- `FossAi.Shell` - `TrayIcon` (значок в трее; пока не поддерживается ОС);
- `FossAi.SystemInfo` - `Machine`: версия ОС, архитектура, имя компьютера, пользователь;
- `FossAi.Packages` - `CurrentPackage`: имя, версия, разрешения своего пакета;
- `FossAi.Native` - `Syscall.Invoke`: сырой системный вызов (нестабилен).

На Windows (отладка в Visual Studio) методы не падают: `IsFossAi == false`.
Подробно: docs/sdk/DOTNET.md в дереве FossAi.
