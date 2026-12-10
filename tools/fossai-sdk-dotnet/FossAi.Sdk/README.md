# FossAi.Sdk

SDK for C# programs that run in FossAi (its own .NET runtime, `/bin/dotnet`).

- `FossAi` - `FossAiRuntime.IsFossAi`, `FossAiRuntime.ApiVersion`;
- `FossAi.Notifications` - `Toast.Show(title, text)`;
- `FossAi.Shell` - `TrayIcon` (tray icon; not supported by the OS yet);
- `FossAi.SystemInfo` - `Machine`: OS version, architecture, computer name, user;
- `FossAi.Packages` - `CurrentPackage`: name, version, permissions of your own package;
- `FossAi.Native` - `Syscall.Invoke`: raw system call (unstable).

On Windows (debugging in Visual Studio) members do not fail: `IsFossAi == false`.
IntelliSense tips are in English and Russian (the installer picks the language).
Docs: see docs/sdk/en and docs/sdk/ru in the FossAi tree, or the SDK installer.

SDK FossAi для C#: подсказки IntelliSense на русском и английском; документация - docs/sdk/ru.
