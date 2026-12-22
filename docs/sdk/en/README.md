# FossAi SDK for C# - documentation

Write programs for **FossAi** in C# with Visual Studio or Rider. You do not need the FossAi source tree or Rust:
install the SDK, create a project from a template, build - and you get an `.fpk` package to install in FossAi.

Language: **English** | [Русский](../ru/README.md)

## Contents

- [Getting started](getting-started.md) - install the SDK, first project, build, install in FossAi.
- [Project templates](templates.md) - "FossAi Console" and "FossAi WinForms", their parameters.
- [Avalonia, ASP.NET and WPF](avalonia.md) - Avalonia windows and web applications on the real .NET 10, WPF through Proton.
- API reference (generated from the XML comments):
  [overview](api/README.md), [FossAi](api/FossAi.md), [FossAi.Notifications](api/FossAi.Notifications.md),
  [FossAi.Shell](api/FossAi.Shell.md), [FossAi.SystemInfo](api/FossAi.SystemInfo.md),
  [FossAi.Packages](api/FossAi.Packages.md), [FossAi.Native](api/FossAi.Native.md).
- [The .fpk package and fossai.toml](packages.md) - manifest, permissions, signing.
- [Compatibility](compatibility.md) - what the FossAi .NET runtime supports and what it does not.
- [Rust SDK](rust-sdk.md) - a short note and where the Rust documentation lives.

## What is in the box

| Part | Where it ends up |
|---|---|
| `cargo-fossai.exe` - the packer that builds `.fpk` after every build | `%USERPROFILE%\.fossai\bin` |
| NuGet package `FossAi.Sdk` (with IntelliSense tips in English and Russian) | local source `FossAi` in `%USERPROFILE%\.fossai\nuget` |
| Project templates `FossAi Console`, `FossAi WinForms` (`FossAi.Templates`) | `dotnet new` (and the Visual Studio / Rider "New project" dialog) |
| This documentation | `%LOCALAPPDATA%\FossAi\SDK\docs`, Start menu shortcut |

## IntelliSense language

The installer asks for the language and installs the tips in it. Visual Studio picks the language of the tips by
its own UI language from the culture folders of the package; **Rider does not read culture folders**, so the
installer also puts the chosen language into the main `FossAi.Sdk.xml` of the local copy of the package.
To switch the language, run the installer again with the other language (`install.cmd -Language en` or `ru`).
