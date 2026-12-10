# FossAi

Runtime detection and the API version.

[API overview](README.md)

_Generated from FossAi.Sdk.xml. Do not edit by hand: run tools/fossai-sdk-installer/docs_tool.py api._

## FossAiRuntime

`FossAi.FossAiRuntime`

Tells where the program runs: inside FossAi or elsewhere, for example under Visual Studio on Windows.

### Constants and fields

#### `ApiVersion`

Version of this SDK's API. It grows when new members appear; old members stay. It matches `fossai_sdk::API_VERSION` of the Rust SDK.

### Properties

#### `IsFossAi`

`true` if the program is executed by the FossAi runtime (`/bin/dotnet`); on Windows and in regular .NET it is `false`, and every SDK member works as a stub instead of failing.
