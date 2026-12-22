# SDK FossAi для C# - документация

Пишите программы для **FossAi** на C# в Visual Studio или Rider. Дерево исходников FossAi и Rust не нужны:
ставите SDK, создаёте проект из шаблона, собираете - и получаете пакет `.fpk`, который ставится в FossAi.

Язык: [English](../en/README.md) | **Русский**

## Содержание

- [Быстрый старт](getting-started.md) - установка SDK, первый проект, сборка, установка в FossAi.
- [Шаблоны проектов](templates.md) - «FossAi Console» и «FossAi WinForms», их параметры.
- [Avalonia, ASP.NET и WPF](avalonia.md) - окна Avalonia и веб-приложения на настоящем .NET 10, WPF через Proton.
- Справочник API (сгенерирован из XML-комментариев):
  [обзор](api/README.md), [FossAi](api/FossAi.md), [FossAi.Notifications](api/FossAi.Notifications.md),
  [FossAi.Shell](api/FossAi.Shell.md), [FossAi.SystemInfo](api/FossAi.SystemInfo.md),
  [FossAi.Packages](api/FossAi.Packages.md), [FossAi.Native](api/FossAi.Native.md).
- [Пакет .fpk и fossai.toml](packages.md) - манифест, разрешения, подпись.
- [Совместимость](compatibility.md) - что поддерживает среда .NET в FossAi и что нет.
- [Rust SDK](rust-sdk.md) - коротко и где лежит документация по Rust.

## Что входит в комплект

| Часть | Куда ставится |
|---|---|
| `cargo-fossai.exe` - упаковщик, который после каждой сборки делает `.fpk` | `%USERPROFILE%\.fossai\bin` |
| Пакет NuGet `FossAi.Sdk` (подсказки IntelliSense на русском и английском) | локальный источник `FossAi` в `%USERPROFILE%\.fossai\nuget` |
| Шаблоны проектов `FossAi Console`, `FossAi WinForms` (`FossAi.Templates`) | `dotnet new` и окно «Создать проект» в Visual Studio / Rider |
| Эта документация | `%LOCALAPPDATA%\FossAi\SDK\docs`, ярлык в меню «Пуск» |

## Язык подсказок IntelliSense

Установщик спрашивает язык и ставит подсказки на нём. Visual Studio выбирает язык подсказок по языку своего
интерфейса из культурных папок пакета; **Rider культурные папки не читает**, поэтому установщик ещё и кладёт
выбранный язык в основной `FossAi.Sdk.xml` локальной копии пакета. Сменить язык - запустить установщик ещё раз
с другим языком (`install.cmd -Language ru` или `en`).
