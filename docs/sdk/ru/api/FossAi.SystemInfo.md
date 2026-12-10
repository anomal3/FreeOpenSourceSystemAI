# FossAi.SystemInfo

Сведения об ОС и компьютере.

[Обзор API](README.md)

_Сгенерировано из FossAi.Sdk.xml. Не правьте вручную: запустите tools/fossai-sdk-installer/docs_tool.py api._

## Machine

`FossAi.SystemInfo.Machine`

Сведения об ОС и компьютере. На Windows - значения самой Windows.

### Свойства

#### `Architecture`

Архитектура: `x86_64` или `aarch64`.

#### `MachineName`

Имя компьютера.

#### `OsName`

Название ОС: `FossAi` (на Windows - `Windows`).

#### `OsVersion`

Версия ОС строкой, например `0.9.1205`.

#### `UserName`

Имя вошедшего в систему пользователя (`root` в живой системе).
