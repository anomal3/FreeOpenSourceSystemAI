# FossAi.Native

Raw kernel calls (unstable).

[API overview](README.md)

_Generated from FossAi.Sdk.xml. Do not edit by hand: run tools/fossai-sdk-installer/docs_tool.py api._

## Syscall

`FossAi.Native.Syscall`

Raw FossAi kernel call - the counterpart of `DllImport` to a system library.

**Unstable.** Numbers and the meaning of arguments belong to the kernel (`crates/user-abi`) and change together with it; use this only when `FossAi.*` has nothing for your need, and check `FossAiRuntime.ApiVersion` and the OS version. Addresses (pointers) cannot be passed: the runtime does not expose memory addresses to C#, only numbers.

### Methods

#### `Invoke(int number, long a0, long a1, long a2)`

Invokes system call `number` with three numeric arguments.

**Parameters**

- `number` - Call number (`user_abi::SYS_*`).
- `a0` - First argument.
- `a1` - Second argument.
- `a2` - Third argument.

**Returns** The kernel's answer (a negative value is an error code `user_abi::ERR_*`).

**Exceptions** `PlatformNotSupportedException` - The program is not running in FossAi.

#### `TryInvoke(int number, out long result, long a0, long a1, long a2)`

The same call, but outside FossAi it returns `false` instead of throwing.

**Parameters**

- `number` - Call number.
- `result` - The kernel's answer.
- `a0` - First argument.
- `a1` - Second argument.
- `a2` - Third argument.

**Returns** `true` if the call was made and `result` is valid.
