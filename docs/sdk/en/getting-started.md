# Getting started

## 1. What you need

- Windows 10/11 x64.
- **.NET SDK 10 or newer** ([download](https://dotnet.microsoft.com/download)). Check: `dotnet --list-sdks`.
- Visual Studio 2022/2026 or JetBrains Rider (or just the command line).
- Nothing else: no Rust, no FossAi source tree.

## 2. Install the SDK

From a release, unpack `FossAi-SDK-<version>-win-x64.zip` (or run `FossAi-SDK-<version>-setup.exe` if the release has one)
and run `install.cmd`. The installer asks for the language (it is also the language of the IntelliSense tips).
Without questions: `install.cmd -Language en -Quiet`.

It does this:

1. puts `cargo-fossai.exe` into `%USERPROFILE%\.fossai\bin` (the packer; the templates look for it there);
2. puts the package `FossAi.Sdk` into the local NuGet source `%USERPROFILE%\.fossai\nuget` and registers the source
   under the name `FossAi` (`dotnet nuget add source`), clears the cached copy of the package;
3. installs the templates (`dotnet new install FossAi.Templates.<version>.nupkg`);
4. copies the documentation to `%LOCALAPPDATA%\FossAi\SDK` and adds a Start menu folder "FossAi SDK".

Restart Visual Studio / Rider afterwards if they were open.

## 3. First project

**Visual Studio / Rider:** New project - search for "FossAi" - "FossAi WinForms" (a window) or "FossAi Console" - name - Create.

**Command line:**

```text
dotnet new fossai-winforms -n MyApp
cd MyApp
dotnet build
```

## 4. Build to .fpk

Every build (Visual Studio "Build", Rider, `dotnet build`) ends with the packer: next to `MyApp.dll` appears
`MyApp.fpk` (for example `bin\Debug\MyApp.fpk`). The build log says `FossAi: package ready`.
If the packer is not installed the build still succeeds, you get only the `.dll` and a warning.

The package is described by `fossai.toml` in the project (name, version, permissions); see [the package format](packages.md).
`dotnet build -p:FossAiSign=true` signs it with your developer key.

## 5. Install in FossAi

Copy `MyApp.fpk` to the FossAi machine (USB stick, SSH `scp`), then in the FossAi terminal:

```text
pkg install /media/MyApp.fpk
```

or double-click the file in "Files". A windowed program appears in the Start menu. A console program is started
in the Terminal: `/bin/dotnet /opt/<package name>/MyApp.dll`. Remove it with `pkg remove <package name>`; list with `pkg list`.

An unsigned package installs with the notice "is not signed". A package signed with your developer key is accepted
only if its public key is in the system's `/os-keys` (there is no way to add one on a ready system in version 1) -
use unsigned packages for now.

## 6. Debugging on Windows

The same project runs under Visual Studio on Windows: `FossAiRuntime.IsFossAi` is `false` and SDK members work as
stubs (`Toast.Show` shows a message box, `Machine` returns Windows values). Test the logic on Windows, then try the package in FossAi.

## Uninstall

Start menu - "FossAi SDK" - "Uninstall FossAi SDK", or `uninstall.cmd` from the unpacked release, or "Apps" in Windows settings.
Your projects and the developer key are not touched.

## Troubleshooting

| Symptom | Reason / fix |
|---|---|
| `.NET SDK 10 or newer was not found` | install it from https://dotnet.microsoft.com/download |
| `Unable to find package FossAi.Sdk` | the source is missing: `dotnet nuget add source %USERPROFILE%\.fossai\nuget -n FossAi` or reinstall |
| warning "packer not found" | `%USERPROFILE%\.fossai\bin\cargo-fossai.exe` is missing: reinstall |
| tips in the wrong language | run the installer again with the other `-Language`; restart the IDE |
