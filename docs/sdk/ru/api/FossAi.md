# FossAi

Определение среды и версия API.

[Обзор API](README.md)

_Сгенерировано из FossAi.Sdk.xml. Не правьте вручную: запустите tools/fossai-sdk-installer/docs_tool.py api._

## FossAiRuntime

`FossAi.FossAiRuntime`

Где работает программа: в FossAi или в другом месте, например в Visual Studio на Windows.

### Константы и поля

#### `ApiVersion`

Версия API этого SDK. Растёт, когда появляются новые члены; старые остаются. Совпадает с `fossai_sdk::API_VERSION` Rust-SDK.

### Свойства

#### `IsFossAi`

`true`, если программа работает в FossAi - на малой среде FossAi `dotnet-lite` или на настоящем .NET компонента `dotnet`; на Windows и в обычном .NET вне FossAi - `false`, и все члены SDK работают заглушками, а не падают.

#### `Kind`

Какая среда исполняет программу (`FossAiRuntimeKind.None` вне FossAi).

## FossAiRuntimeKind

`FossAi.FossAiRuntimeKind`

Какая среда исполняет программу в FossAi.

### Константы и поля

#### `CoreClr`

Настоящий .NET (CoreCLR) компонента `dotnet`: SDK говорит с ядром через `libfossai.so` (P/Invoke).

#### `Lite`

Малая среда FossAi `dotnet-lite` (`crates/clr-vm`): программы WinForms и небольшие утилиты.

#### `None`

Не FossAi: Windows, Visual Studio, обычный .NET в другой системе. Члены SDK - заглушки.
