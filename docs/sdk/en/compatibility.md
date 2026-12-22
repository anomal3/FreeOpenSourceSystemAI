# Compatibility

## What FossAi.Sdk promises

- Within `FossAiRuntime.ApiVersion = 2` (FossAi.Sdk 1.1.0; everything of 1.0 stays): names and signatures of public members of `FossAi.*` stay (except `FossAi.Native`).
- `ApiVersion` grows when members are added; old programs keep building and running. A breaking change comes only as a new name.
- **Not promised:** `FossAi.Native.Syscall` (call numbers belong to the kernel), anything in `FossAi.Internal`.
- Known limits: `TrayIcon.IsSupported` is `false` (the desktop has no call for tray icons yet); `Toast` needs no permission;
  pointers cannot be passed to `Syscall.Invoke` on `dotnet-lite` (C# has no memory addresses in that runtime); on the real .NET
  `Syscall.Invoke` lets through only the calls of the SDK gate (notification, system text, clipboard).

## What the FossAi .NET runtimes run

FossAi has two runtimes and one command, `dotnet`:

- **The real .NET 10** - network components `dotnet` (runtime and ASP.NET Core 10.0.16, installed from Settings or by the
  installer) and `dotnet-sdk` (SDK 10.0.405). It is Microsoft's official .NET for Linux x64: everything works - threads,
  networking and `HttpClient`, ASP.NET Core (Kestrel), JIT, P/Invoke, NuGet packages with native libraries
  (`runtimes/linux-x64/native`), `System.Reflection.Emit`, ICU; with `dotnet-sdk` - `dotnet new`, `dotnet run`, `dotnet build`
  in the FossAi terminal. Target: `net10.0`. FossAi.Sdk 1.1.0 reaches the kernel there through `libfossai.so` (P/Invoke),
  `FossAiRuntime.Kind == CoreClr`. It has no WinForms windows yet.
- **The own runtime `dotnet-lite`** - the small FossAi runtime in the image; WinForms programs (`net10.0-windows`) run on it,
  and everything does when the components are not installed. It gets no new features. What it can do is below.

With the component installed `dotnet X.dll` runs on the real .NET, except WinForms assemblies; always the own runtime:
`dotnet-lite X.dll`. Packages need no change: `start=/bin/dotnet X.dll` works on both.

The own runtime (`dotnet-lite`) is not Microsoft's .NET. Assemblies built by the regular .NET SDK run
unchanged when they use what the runtime implements. Target: `net10.0` or `net10.0-windows` (WinForms).

Works (verified by the samples of the FossAi tree):

- the base class library: strings, numbers, `decimal`, dates, collections, `Dictionary`/`HashSet`, `PriorityQueue`, LINQ, generics, exceptions, `async`/`await`, `Task`;
- files in the program's own directory;
- WinForms: `Form`, `Button`, `Label`, `TextBox`, `CheckBox`, lists, tabs, layouts, `Timer`, `System.Drawing` painting in `Paint`, keyboard, `MessageBox`, open/save file dialogs.

Not promised on `dotnet-lite` (available on the real .NET): native code (P/Invoke, NuGet packages with native libraries), `System.Reflection.Emit`; nowhere: COM, WPF/MAUI. There is no DPI scaling:
form sizes are pixels as written (the template sets `AutoScaleMode.None`). When in doubt, build a small sample and run it in FossAi.
Network and files outside the program directory depend on the package `permissions` (`net`, `files`).

The runtime version is tied to the system image: a program built for it runs where `/bin/dotnet` exists (check `pkg list`, `run /bin/dotnet`).

## Windows (debugging)

`FossAiRuntime.IsFossAi == false`; `Toast.Show` writes to `Debug` and shows a `MessageBox`; `Machine` returns Windows values;
`CurrentPackage.IsInstalled == false`; `Syscall.Invoke` throws `PlatformNotSupportedException` (`TryInvoke` returns `false`).

## Other languages

Any language with the Linux ABI (C, Rust, Go ...) runs on FossAi without the SDK; Linux, Windows (Wine/Proton) and Java programs also run.
See the FossAi tree: `docs/sdk/COMPAT.md` (Russian).
