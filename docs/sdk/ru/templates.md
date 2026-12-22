# Шаблоны проектов

Ставятся вместе с SDK (пакет `FossAi.Templates`). Имена в Visual Studio / Rider и в `dotnet new`:

| Шаблон | Короткое имя | Цель | Что получится |
|---|---|---|---|
| FossAi WinForms | `fossai-winforms` | `net10.0-windows`, WinForms | окно с надписью, кнопками, уведомлением и сведениями о системе |
| FossAi Console | `fossai-console` | `net10.0` | консольная программа (в «Пуске» её нет; запуск в Терминале) |
| FossAi Avalonia | `fossai-avalonia` | `net10.0`, Avalonia 11 | окно Avalonia на настоящем .NET 10 (компонент `dotnet`), см. [Avalonia, ASP.NET и WPF](avalonia.md) |
| FossAi ASP.NET Core | `fossai-web` | `net10.0`, ASP.NET Core | веб-приложение Kestrel, запуск по требованию из «Пуска» |

```text
dotnet new fossai-winforms -n MyApp --Summary "Моя программа" --Permissions "files"
dotnet new fossai-console -n MyTool
```

## Параметры

| Параметр | По умолчанию | Смысл |
|---|---|---|
| `--Summary` | `My FossAi program` | описание в «Пуске» и в пакете |
| `--Permissions` | `files` | список через пробел из `net files windows devices jit` (см. [пакеты](packages.md)); окну нужно `windows` - допишите в `fossai.toml`, если требуется |

Имя пакета - имя проекта строчными буквами. Описания шаблонов локализованы: при русском языке интерфейса dotnet
показывает их по-русски (названия шаблонов не меняются).

## Что внутри проекта

- `MyApp.csproj` - ссылка на пакет NuGet `FossAi.Sdk` (`Version="1.*"`) и цель `FossAiPack`, которая после сборки запускает упаковщик.
  Свойства: `FossAiPacker` (путь к `cargo-fossai.exe`), `FossAiSign` (`true` - подписать ключом разработчика).
- `fossai.toml` - манифест пакета (имя, версия, описание, разрешения, главная сборка).
- `Program.cs` (и `MainForm.cs` для WinForms) - образец кода с комментариями на английском и русском.

О WinForms: автомасштабирование выключено (`AutoScaleMode.None`), размеры в пикселях, окно одинаково на любом экране FossAi.
WPF среда FossAi не поддерживает, поэтому шаблона WPF нет (см. [совместимость](compatibility.md)).

## Управление шаблонами

```text
dotnet new list fossai
dotnet new uninstall FossAi.Templates
```
