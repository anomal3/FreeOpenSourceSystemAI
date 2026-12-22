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

`true` if the program runs in FossAi - on the FossAi runtime `dotnet-lite` or on the real .NET of the `dotnet` component; on Windows and in regular .NET elsewhere it is `false`, and every SDK member works as a stub instead of failing.

#### `Kind`

Which runtime executes the program (`FossAiRuntimeKind.None` outside FossAi).

## FossAiRuntimeKind

`FossAi.FossAiRuntimeKind`

Which runtime executes the program in FossAi.

### Constants and fields

#### `CoreClr`

The real .NET (CoreCLR) of the `dotnet` component: the SDK talks to the kernel through `libfossai.so` (P/Invoke).

#### `Lite`

The small FossAi runtime `dotnet-lite` (`crates/clr-vm`): WinForms programs and small tools.

#### `None`

Not FossAi: Windows, Visual Studio, regular .NET elsewhere. SDK members are stubs.
