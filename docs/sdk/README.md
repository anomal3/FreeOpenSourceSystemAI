# FossAi SDK

**C# (Visual Studio / Rider), installer for third-party developers - no FossAi tree, no Rust:**

- [English documentation](en/README.md) - getting started, templates, API reference, packages, compatibility.
- [Русская документация](ru/README.md) - быстрый старт, шаблоны, справочник API, пакеты, совместимость.
- Installer and build of the release: `tools/fossai-sdk-installer` (`build-release.ps1` -> `build\sdk-release\`).
- For tree developers: [DOTNET.md](DOTNET.md) (how the C# SDK talks to the kernel) and `tools\fossai-templates\install.cmd`.

**Rust SDK** (needs the FossAi tree) - the rest of this page (in Russian), [API.md](API.md), [PACKAGES.md](PACKAGES.md), [COMPAT.md](COMPAT.md).

---

# FossAi SDK: первая программа за 15 минут

SDK (`API_VERSION = 1`) позволяет написать программу для FossAi, не зная
внутренностей ОС: окно, рисование, ввод, файлы, диалог выбора файла,
информация о системе. Состав:

- крейт [`crates/fossai-sdk`](../../crates/fossai-sdk) - библиотека (тонкий фасад над тем, чем собраны «Файлы», «Блокнот» и другие программы системы);
- инструмент [`tools/cargo-fossai`](../../tools/cargo-fossai) - `cargo fossai new|build|pack|run|key` (шаблоны Rust и C#);
- пример [`examples/hello`](../../examples/hello) - окно с текстом и кнопкой, по кнопке - уведомление.

Справочник: [API.md](API.md). Формат пакета и разрешения: [PACKAGES.md](PACKAGES.md).
Правила совместимости: [COMPAT.md](COMPAT.md).

## 1. Установка (один раз)

Нужны: дерево FossAi (этот репозиторий), Rust `nightly` (его выберет `rust-toolchain.toml`
репозитория и проекта), компоненты `rust-src`.

```text
cd <FossAi>
cargo install --path tools/cargo-fossai          # даёт подкоманду `cargo fossai`
cargo fossai key                                  # ключ разработчика ~/.fossai/dev-key (один раз)
```

Дерево инструмент находит сам: `--sdk <путь>`, `$FOSSAI_ROOT`, `~/.fossai/root`
(файл с путём), либо поднимаясь по каталогам от проекта.

## 2. Новый проект

```text
cargo fossai new demo
cd demo
```

Появятся `Cargo.toml` (зависимость `fossai-sdk` по пути), `rust-toolchain.toml`,
`fossai.toml` (манифест пакета) и `src/main.rs` (окно с кнопкой).

## 3. Сборка

```text
cargo fossai build            # отладочная
cargo fossai build --release  # меньше и быстрее
cargo fossai build --arch aarch64
```

Это тот же способ, что у программ системы (`cargo xtask build`): таргет
`x86_64-unknown-none` / `aarch64-unknown-none`, `-Zbuild-std`, компоновочный сценарий
`crates/user-progs/user.ld`, позиционно-независимый образ. Первая сборка долгая
(пересобираются `core` и `alloc`), следующие быстрые.

## 4. Пакет

```text
cargo fossai pack --unsigned   # target/fossai/demo-0.1.0.fpk, без подписи
cargo fossai pack              # подписан вашим ключом разработчика
```

Подписанный вашим ключом пакет система поставит, только если открытый ключ
(`cargo fossai key` печатает строку `ed25519 <hex>`) есть в её `/os-keys`. Для
первой пробы берите `--unsigned`: `pkg` ставит такой пакет, предупредив
«is not signed». Подробности - в [PACKAGES.md](PACKAGES.md).

## 5. Запуск и установка на машине

```text
cargo fossai run              # печатает шаги; `--launch` ещё и стартует QEMU
```

Шаги:

```text
cd <FossAi>
cargo xtask run --installed --ssh                      # установленная система в QEMU, SSH на 127.0.0.1:2222
scp -P 2222 target/fossai/demo-0.1.0.fpk roman@127.0.0.1:/tmp/
ssh -p 2222 roman@127.0.0.1 "pkg install /tmp/demo-0.1.0.fpk"
```

Программа появится в «Пуске» (поле `start=` манифеста) и лежит в `/opt/demo/bin/demo`.
На реальной машине: положите `.fpk` на флешку и выполните `pkg install /media/demo-0.1.0.fpk`.
Удалить: `pkg remove demo`, список: `pkg list`.

## Что дальше

Откройте `examples/hello/src/main.rs`; события ввода - методы `App`; рисуйте
только функциями из `fossai_sdk::ui`, чтобы программа следовала теме и масштабу.
Программы на Си и любой язык с ABI Linux - в [COMPAT.md](COMPAT.md).

## Честно о версии 1

- Уведомление системной карточкой работает с 10.12 (`SYS_NOTIFY`): `notify::post`
  отвечает `Error::Unsupported` только на ядре старше. Значок в трее **пока
  недоступен** (в столе нет вызова для значков чужих программ):
  `TrayIcon::create` отвечает `Error::Unsupported`. `notify::Banner` - плашка в своём окне.
- Запроса разрешения у человека во время работы нет: `permissions::request` смотрит
  на манифест установленного пакета.
- Шаблона на Си в `cargo fossai new` нет (см. COMPAT.md, как собирать Си через
  `freeos-cc`). Шаблон C# есть - следующий раздел.

## Программа на C#

### Шаблон для Visual Studio и Rider (сборка сразу даёт .fpk)

Один раз: `tools\fossai-templates\install.cmd` — собирает упаковщик в `%USERPROFILE%\.fossai\bin` и ставит шаблон проекта (`dotnet new install`). Нужны .NET SDK 10+ и Rust.

После этого:
- **Visual Studio / Rider:** «Создать проект» → «FossAi WinForms» → имя → «Собрать». Рядом с `.dll` в `bin\<Конфигурация>\` появляется `<Имя>.fpk` — его и ставят в FossAi (`pkg install <Имя>.fpk`). В окне вывода сборки: `FossAi: пакет готов - …`.
- **Командная строка:** `dotnet new fossai-winforms -n MyApp`, `cd MyApp`, `dotnet build`.
- **Консольная программа:** шаблон «FossAi Console» (`dotnet new fossai-console -n MyTool`). В «Пуске» её нет (`console = true` в `fossai.toml`); после `pkg install MyTool.fpk` запуск в Терминале: `/bin/dotnet /opt/mytool/MyTool.dll [аргументы]`.
- **WPF** своя среда .NET и Mono не поддерживают (нет PresentationFramework/milcore) — шаблона нет; окно — WinForms.
- Имя пакета, версия, описание и разрешения — в `fossai.toml` проекта. Подписать ключом разработчика: `dotnet build -p:FossAiSign=true`.
- Без установленного упаковщика сборка не падает: собирается только `.dll` и выводится предупреждение, как его поставить.
- Пакет шаблона для NuGet: `dotnet pack tools\fossai-templates\FossAi.Templates.csproj`.

### FossAi.Sdk - пространства имён FossAi для C#

Проект из шаблона уже ссылается на пакет NuGet `FossAi.Sdk` (`install.cmd` собирает его в
`%USERPROFILE%\.fossai\nuget` и регистрирует источник `FossAi`): `Toast.Show`, `Machine`,
`CurrentPackage`, `Syscall.Invoke`. Подробно - [DOTNET.md](DOTNET.md).

### Через cargo fossai

Тот же `cargo fossai` делает проект на C# с окном WinForms. Нужен **.NET SDK 10 или новее**
на вашем ПК (без него `build` скажет об этом и остановится); дерево FossAi для C# не нужно.

```text
cargo fossai new demo-cs --lang cs                  # своя среда .NET (по умолчанию)
cargo fossai new demo-cs --lang cs --runtime mono   # Mono, программа для .NET Framework 4.x
cd demo-cs
cargo fossai build                                  # dotnet build -c Release -> bin/fossai/
cargo fossai pack --unsigned                        # target/fossai/demo-cs-0.1.0.fpk
cargo fossai run                                    # шаги установки, как для Rust
```

В проекте: `demo-cs.csproj`, `Program.cs` (окно с надписью и кнопкой: по щелчку меняется текст,
на третьем - `MessageBox`) и `fossai.toml` с `type = "dotnet"`, `runtime = "clr"|"mono"` и
`bin = "demo-cs.dll"` (для Mono `demo-cs.exe`). Остальные поля (`name`, `version`, `summary`,
`caption`, `permissions`) - те же, что у Rust-проекта; для окна нужно `permissions = "windows"`.

**Как система запускает .NET.** Своя среда: `/bin/dotnet /opt/<имя>/<имя>.dll` (`crates/clr-vm`,
`crates/clr-meta`; рядом с dll лежит `<имя>.runtimeconfig.json`, как у образцов
[`tools/dotnet/samples`](../../tools/dotnet/samples)). Mono: `/bin/mono /opt/<имя>/<имя>.exe`
(образцы [`ports/mono/samples`](../../ports/mono/samples)). `pack` кладёт сборку, runtimeconfig
(у Mono - `.config`) и соседние dll в корень пакета, то есть в `/opt/<имя>/`, а строку запуска
пишет в `start=` манифеста: по ней программа попадает в «Пуск». Права порождённой программы -
из `permissions=` пакета, хотя исполняемый файл - системный `/bin/dotnet`.

**Сборка.** Своя среда: `dotnet build -c Release -o bin/fossai` для `net10.0-windows`
(`UseWindowsForms`, как у образцов). Mono: `csc` из .NET Framework (путь Windows
`Framework64\v4.0.30319`) или `csc`/`mcs` из PATH, иначе `dotnet build` проекта под `net472`
(язык C# 5, ссылочные сборки .NET Framework скачает NuGet). `--arch` и `--release` для C#
не нужны: сборка одна на все архитектуры.

Что из .NET поддерживает своя среда - в [COMPAT.md](COMPAT.md#программы-на-c-net). Проверка:
сценарий `cargo xtask test -r -a x86_64 -s sdk-cs` на установленном диске (после `-s install`; нужен пакет `build/sdk-test/demo-cs/target/fossai/demo-cs-0.1.0.fpk` из `new demo-cs --lang cs`, `build`, `pack --unsigned`): ставит `pkg install`, открывает окно из «Пуска», щёлкает кнопку.
