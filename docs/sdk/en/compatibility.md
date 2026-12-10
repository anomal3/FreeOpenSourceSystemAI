# Compatibility

## What FossAi.Sdk promises

- Within `FossAiRuntime.ApiVersion = 1`: names and signatures of public members of `FossAi.*` stay (except `FossAi.Native`).
- `ApiVersion` grows when members are added; old programs keep building and running. A breaking change comes only as a new name.
- **Not promised:** `FossAi.Native.Syscall` (call numbers belong to the kernel), anything in `FossAi.Internal`.
- Known limits: `TrayIcon.IsSupported` is `false` (the desktop has no call for tray icons yet); `Toast` needs no permission;
  pointers cannot be passed to `Syscall.Invoke` (C# has no memory addresses in this runtime).

## What the FossAi .NET runtime runs

Your program is executed by the FossAi runtime (`/bin/dotnet`), not by Microsoft's .NET. Assemblies built by the regular .NET SDK run
unchanged when they use what the runtime implements. Target: `net10.0` or `net10.0-windows` (WinForms).

Works (verified by the samples of the FossAi tree):

- the base class library: strings, numbers, `decimal`, dates, collections, `Dictionary`/`HashSet`, `PriorityQueue`, LINQ, generics, exceptions, `async`/`await`, `Task`;
- files in the program's own directory;
- WinForms: `Form`, `Button`, `Label`, `TextBox`, `CheckBox`, lists, tabs, layouts, `Timer`, `System.Drawing` painting in `Paint`, keyboard, `MessageBox`, open/save file dialogs.

Not promised: native code (P/Invoke, COM, NuGet packages with native libraries), `System.Reflection.Emit`, WPF/MAUI. There is no DPI scaling:
form sizes are pixels as written (the template sets `AutoScaleMode.None`). When in doubt, build a small sample and run it in FossAi.
Network and files outside the program directory depend on the package `permissions` (`net`, `files`).

The runtime version is tied to the system image: a program built for it runs where `/bin/dotnet` exists (check `pkg list`, `run /bin/dotnet`).

## Windows (debugging)

`FossAiRuntime.IsFossAi == false`; `Toast.Show` writes to `Debug` and shows a `MessageBox`; `Machine` returns Windows values;
`CurrentPackage.IsInstalled == false`; `Syscall.Invoke` throws `PlatformNotSupportedException` (`TryInvoke` returns `false`).

## Other languages

Any language with the Linux ABI (C, Rust, Go ...) runs on FossAi without the SDK; Linux, Windows (Wine/Proton) and Java programs also run.
See the FossAi tree: `docs/sdk/COMPAT.md` (Russian).
