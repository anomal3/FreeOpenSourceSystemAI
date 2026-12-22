# Project templates

Installed with the SDK (package `FossAi.Templates`). Names in Visual Studio / Rider and `dotnet new`:

| Template | Short name | Target | Result |
|---|---|---|---|
| FossAi WinForms | `fossai-winforms` | `net10.0-windows`, WinForms | a window with a label, buttons, a notification and system information |
| FossAi Console | `fossai-console` | `net10.0` | a console program (not in the Start menu; run in the Terminal) |
| FossAi Avalonia | `fossai-avalonia` | `net10.0`, Avalonia 11 | an Avalonia window on the real .NET 10 (component `dotnet`), see [Avalonia, ASP.NET and WPF](avalonia.md) |
| FossAi ASP.NET Core | `fossai-web` | `net10.0`, ASP.NET Core | a Kestrel web application, started on demand from Start |

```text
dotnet new fossai-winforms -n MyApp --Summary "My program" --Permissions "files"
dotnet new fossai-console -n MyTool
```

## Parameters

| Parameter | Default | Meaning |
|---|---|---|
| `--Summary` | `My FossAi program` | description in the Start menu and in the package |
| `--Permissions` | `files` | space-separated list of `net files windows devices jit` (see [packages](packages.md)); a window needs `windows` - set it in `fossai.toml` if the program needs it |

The package name is the project name in lower case. The template descriptions are localized: dotnet shows them in Russian
when the UI language is Russian (the template names stay the same).

## What is in a project

- `MyApp.csproj` - references the NuGet package `FossAi.Sdk` (`Version="1.*"`) and has the `FossAiPack` target that runs the packer after the build.
  Properties: `FossAiPacker` (path of `cargo-fossai.exe`), `FossAiSign` (`true` - sign with the developer key).
- `fossai.toml` - package manifest (name, version, summary, permissions, entry assembly).
- `Program.cs` (and `MainForm.cs` for WinForms) - the sample code with English and Russian comments.

WinForms notes: auto-scaling is off (`AutoScaleMode.None`), sizes are in pixels, the same on every FossAi screen.
WPF is not supported by the FossAi runtime, so there is no WPF template (see [compatibility](compatibility.md)).

## Manage templates

```text
dotnet new list fossai
dotnet new uninstall FossAi.Templates
```
