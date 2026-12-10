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

`true`, если программу исполняет среда FossAi (`/bin/dotnet`); на Windows и в обычном .NET - `false`, и все члены SDK работают заглушками, а не падают.
