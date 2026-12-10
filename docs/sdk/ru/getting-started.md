# Быстрый старт

## 1. Что нужно

- Windows 10/11 x64.
- **.NET SDK 10 или новее** ([скачать](https://dotnet.microsoft.com/download)). Проверка: `dotnet --list-sdks`.
- Visual Studio 2022/2026 или JetBrains Rider (или только командная строка).
- Больше ничего: ни Rust, ни дерева исходников FossAi.

## 2. Установка SDK

Из выпуска распакуйте `FossAi-SDK-<версия>-win-x64.zip` (или запустите `FossAi-SDK-<версия>-setup.exe`, если он есть в выпуске)
и запустите `install.cmd`. Установщик спросит язык - это же язык подсказок IntelliSense.
Без вопросов: `install.cmd -Language ru -Quiet`.

Что он делает:

1. кладёт `cargo-fossai.exe` в `%USERPROFILE%\.fossai\bin` (упаковщик; шаблоны ищут его там);
2. кладёт пакет `FossAi.Sdk` в локальный источник NuGet `%USERPROFILE%\.fossai\nuget`, регистрирует источник
   с именем `FossAi` (`dotnet nuget add source`) и сбрасывает кэшированную копию пакета;
3. ставит шаблоны (`dotnet new install FossAi.Templates.<версия>.nupkg`);
4. копирует документацию в `%LOCALAPPDATA%\FossAi\SDK` и добавляет в «Пуск» папку «FossAi SDK».

Если Visual Studio / Rider были открыты - перезапустите их.

## 3. Первый проект

**Visual Studio / Rider:** «Создать проект» - найти «FossAi» - «FossAi WinForms» (окно) или «FossAi Console» - имя - «Создать».

**Командная строка:**

```text
dotnet new fossai-winforms -n MyApp
cd MyApp
dotnet build
```

## 4. Сборка в .fpk

Каждая сборка (Visual Studio «Собрать», Rider, `dotnet build`) заканчивается упаковщиком: рядом с `MyApp.dll` появляется
`MyApp.fpk` (например `bin\Debug\MyApp.fpk`). В журнале сборки строка `FossAi: package ready / пакет готов`.
Если упаковщика нет, сборка не падает: получится только `.dll` и предупреждение.

Пакет описывает `fossai.toml` в проекте (имя, версия, разрешения); см. [формат пакета](packages.md).
`dotnet build -p:FossAiSign=true` подписывает пакет вашим ключом разработчика.

## 5. Установка в FossAi

Скопируйте `MyApp.fpk` на машину с FossAi (флешка, `scp` по SSH), затем в терминале FossAi:

```text
pkg install /media/MyApp.fpk
```

или двойной щелчок по файлу в «Файлах». Оконная программа появится в «Пуске». Консольная запускается в
Терминале: `/bin/dotnet /opt/<имя пакета>/MyApp.dll`. Удалить: `pkg remove <имя пакета>`; список: `pkg list`.

Неподписанный пакет ставится с сообщением «is not signed». Пакет, подписанный вашим ключом, система примет, только
если его открытый ключ есть в `/os-keys` (добавить ключ на готовую систему в версии 1 нельзя) - пока
используйте неподписанные пакеты.

## 6. Отладка на Windows

Тот же проект запускается в Visual Studio на Windows: `FossAiRuntime.IsFossAi` равно `false`, а члены SDK работают
заглушками (`Toast.Show` показывает окно сообщения, `Machine` отдаёт значения Windows). Отлаживайте логику на Windows,
потом пробуйте пакет в FossAi.

## Удаление

«Пуск» - «FossAi SDK» - «Удалить FossAi SDK», или `uninstall.cmd` из распакованного выпуска, или «Приложения» в параметрах Windows.
Ваши проекты и ключ разработчика не затрагиваются.

## Если что-то не работает

| Признак | Причина / что делать |
|---|---|
| `Не найден .NET SDK 10 или новее` | установите с https://dotnet.microsoft.com/download |
| `Unable to find package FossAi.Sdk` | нет источника: `dotnet nuget add source %USERPROFILE%\.fossai\nuget -n FossAi` или переустановите SDK |
| предупреждение «упаковщик не найден» | нет `%USERPROFILE%\.fossai\bin\cargo-fossai.exe`: переустановите SDK |
| подсказки не на том языке | запустите установщик ещё раз с другим `-Language`; перезапустите IDE |
