# Avalonia, ASP.NET Core and WPF

Language: **English** | [Русский](../ru/avalonia.md)

New windowed C# programs for FossAi are written with **Avalonia 11** (cross-platform XAML, MIT), web applications and
services with **ASP.NET Core 10** (Kestrel). Both run on the real .NET 10 - the FossAi network component `dotnet`
(CoreCLR; installed together with the program: the package says `requires dotnet`). Existing **WPF** programs run as
Windows programs through Proton - see below what is checked.

| What | Template | Started by |
|---|---|---|
| An Avalonia 11 window | `dotnet new fossai-avalonia` | `/bin/dotnet` -> .NET 10 (component `dotnet`), platform `Avalonia.FossAi` |
| An ASP.NET Core web application | `dotnet new fossai-web` | `/bin/dotnet` -> .NET 10 with ASP.NET Core; on demand |
| WinForms | `dotnet new fossai-winforms` | `/bin/dotnet` -> .NET 10 of the `dotnet` component (FossAi WinForms framework), without it - the own runtime |
| WPF (a ready Windows program) | - | Proton + .NET Desktop Runtime in the prefix |

## Avalonia: the Avalonia.FossAi platform

The NuGet package `Avalonia.FossAi` (sources: `tools/fossai-sdk-dotnet/Avalonia.FossAi`) is the Avalonia platform layer
for the FossAi desktop. A program enables it with one line:

```csharp
public static AppBuilder BuildAvaloniaApp() => AppBuilder.Configure<App>()
    .UseFossAiOr(b => b.UsePlatformDetect())   // FossAi, else the usual platform (debugging on Windows)
    .WithInterFont();
```

What it does:

- **Windows** are real FossAi desktop windows (`SYS_WINOPEN`): title, size, resizing by the user (`WIN_RESIZE`),
  closing (with the `Closing` question), several windows per program (up to 8), modal dialogs `ShowDialog(owner)` -
  the owner and modality of the desktop (`SYS_WINOWNER`, centred over the owner), minimum and maximum size
  (`SYS_WINLIMITS`), full screen, minimize.
- **Output**: Avalonia.Skia draws straight into the window surface (pages of the program shown by the compositor),
  a frame goes to the screen with `SYS_WINCOMMIT`; nothing is copied. The pixel format comes from `SysInfo` (RGB/BGR).
- **Input**: mouse (buttons, moves, capture while dragging, wheel, leaving), keyboard with the desktop layouts (the
  character of the layout comes as text input, shortcuts by the Latin letter of the key: `Ctrl+C` in any layout),
  modifier keys, arrows, F1-F12. No IME (the desktop has none yet).
- **Clipboard**: the desktop clipboard (`SYS_CLIPBOARD`), text.
- **Cursors**: the desktop pointer shapes (`SYS_WINCURSOR`): arrow, text, hand, move, resize, not allowed, hidden.
- **File dialogs**: `StorageProvider.OpenFilePickerAsync` / `SaveFilePickerAsync` / `OpenFolderPickerAsync` open the
  system window `/bin/filedlg` (the same as Notepad and WinForms have), modal to the program's window.
- **Scale and theme**: the desktop scale of "Settings" (`RenderScaling`), the light or dark desktop theme
  (`RequestedThemeVariant="Default"` follows it, a change is picked up live).
- **Fonts**: embedded Inter (`Avalonia.Fonts.Inter`, Latin and Cyrillic); Skia is the build without fontconfig
  (`SkiaSharp.NativeAssets.Linux.NoDependencies`, glibc only).
- Popup menus, lists and tooltips are drawn inside the window (overlay popups).

Not there: tray icon, drag and drop between programs, custom cursor images, IME, several monitors (one screen - the
primary one).

### How it works

An Avalonia program is a program of the Linux layer (CoreCLR linux-x64). The native FossAi window calls reach it
through the SDK gate `/dev/fossai-sdk` (`crates/kernel/src/linux/fossaisdk.rs`, version 2): `Avalonia.FossAi` calls
`fossai_syscall` of `libfossai.so` of the `dotnet` component, or the same `ioctl` straight from C# when the library is
not there. The gate passes only the SDK calls: windows (the kernel checks the package's `windows` right), `SysInfo`,
the clipboard, desktop cards. A window belongs to the thread that opened it, so the UI thread makes every window call:
the `Avalonia.FossAi` dispatcher polls the window events itself (`SYS_WINEVENT` does not wait) - every 4 ms while input
flows, 16 ms when quiet, 50 ms after 10 seconds of rest; the render timer ticks on this thread too.

Nothing stays in memory when idle: Avalonia and Skia are part of the program's package; the window closed - no process.

## ASP.NET Core: the fossai-web template

```text
dotnet new fossai-web -n MySite
cd MySite && dotnet build -c Release      # bin\Release\MySite.fpk
```

It is Kestrel with the page `wwwroot/index.html` and `GET /api/hello?name=...` (JSON). The address: the first argument,
`ASPNETCORE_URLS` or `http://0.0.0.0:5080`. The package asks for `net files` and installs like any program.

**Nothing runs by default.** Start has "MySite (запустить сервер)": it opens a terminal with the server, Ctrl+C or
closing the tab stops it. For a server that starts with the system add the line
`on /bin/dotnet /opt/mysite/MySite.dll` to the start-up list (`/etc/autostart`, the «Автозагрузка» window).

## The package: runtime = "coreclr"

The `fossai-avalonia` and `fossai-web` templates write in `fossai.toml`:

```toml
type = "dotnet"
runtime = "coreclr"   # the real .NET 10 of the dotnet component
bin = "MyApp.dll"
```

The packer (`cargo-fossai`) puts **the whole** build output into the package (assemblies, `*.deps.json`,
`*.runtimeconfig.json`, native NuGet libraries of `runtimes/linux-x64`, `wwwroot`) without symbols, documentation and
native files of other systems, and writes `start=/bin/dotnet /opt/<name>/<bin>` and `requires dotnet`. `/bin/dotnet`
hands such a program to CoreCLR; when the native CoreCLR comes only it changes, packages need no rebuild.

## WPF: through Proton

WPF is Windows-only (DirectX, `PresentationCore` on Win32); FossAi has no WPF of its own and none is planned. A ready
WPF program can run as a Windows program through Proton:

1. `pkg install proton`.
2. The .NET Desktop Runtime into the Wine prefix, silently (Microsoft's installer):
   `wine windowsdesktop-runtime-10.0.16-win-x64.exe /install /quiet /norestart`.
3. `wine MyWpfApp.exe` (or a double click on the `.exe` in Files).

What is checked - the scenario `wpf-proton` (`tools/fossai-sdk-dotnet/samples/WpfCheck`): a WPF window on .NET 10.0.16 opens (software rendering, render tier 0); a button, a two-way `TextBox` binding, selecting a DataGrid row and a MessageBox work (22.12). In QEMU installing the .NET Desktop Runtime into a new prefix takes about 9 minutes, the first start of the program up to its window about a minute. Limits: the console output of the program in Wine shows Cyrillic as `?`; the MessageBox surface is larger than the box (a dark band); the selected DataGrid row is hardly visible; running the installer again in an old prefix after a Proton reinstall did not finish (ROADMAP, "Known problems").

**New programs: Avalonia** - the same XAML and MVVM, FossAi windows without Wine, many times less memory and disk.

## Checks

QEMU scenarios (`cargo xtask test -r -a x86_64 -s install,<scenario>`): `avalonia-hello` (window, button, field, list,
second window, dialog, file dialog, clipboard), `avalonia-grid` (DataGrid and ControlCatalog controls),
`dotnet-templates` (packages of the `fossai-avalonia` and `fossai-web` templates), `wpf-proton`.
