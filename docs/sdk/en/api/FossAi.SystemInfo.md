# FossAi.SystemInfo

Information about the OS and the computer.

[API overview](README.md)

_Generated from FossAi.Sdk.xml. Do not edit by hand: run tools/fossai-sdk-installer/docs_tool.py api._

## Machine

`FossAi.SystemInfo.Machine`

Information about the OS and the computer. On Windows these are the values of Windows itself.

### Properties

#### `Architecture`

Architecture: `x86_64` or `aarch64`.

#### `MachineName`

Computer name.

#### `OsName`

OS name: `FossAi` (`Windows` on Windows).

#### `OsVersion`

OS version as text, for example `0.9.1205`.

#### `UserName`

Name of the signed-in user (`root` on a live system).
