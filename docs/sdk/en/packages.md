# The .fpk package and fossai.toml

An `.fpk` file is what you install in FossAi. The packer (`cargo-fossai.exe`, run by the project build) creates it from the build
output folder and `fossai.toml`.

## fossai.toml

```toml
name = "myapp"            # package name; the program lives in /opt/myapp
version = "0.1.0"
summary = "My program"    # description
caption = "My App"        # Start menu caption (windowed programs)
permissions = "files"     # what the program needs, space separated
type = "dotnet"           # a .NET program
runtime = "clr"           # the FossAi runtime /bin/dotnet
bin = "MyApp.dll"         # main assembly
console = true            # console program: no Start menu entry (console template only)
```

The packer puts the assembly, `<name>.runtimeconfig.json` and neighbouring `.dll` files (including `FossAi.Sdk.dll`) into the root
of the package, i.e. into `/opt/<name>/`. The run line (`start=`) is written to the manifest: that is how a program gets into the Start menu.

## Permissions

| Name | Meaning |
|---|---|
| `net` | sockets and name resolution |
| `files` | files outside the package directory (declared; not enforced yet) |
| `windows` | a window on the desktop |
| `devices` | a PCI device (driver); the package **must be signed with the system key** |
| `jit` | writable+executable memory (Java, V8); not part of "everything" |

A package without `permissions` gets nothing beyond its own directory. An unknown name makes the whole package rejected
(the packer checks it beforehand). From code: `CurrentPackage.HasPermission("net")`.

## Signing

Ed25519 over the SHA-256 of the header and the manifest. `pkg install` checks the signature against the keys in `/os-keys`:

- signed, but the key is not in `/os-keys` - **refused**;
- unsigned - installed with the notice "is not signed" (not for `devices`: refused);
- signed with a trusted key - "signature ok".

Create your developer key with `cargo-fossai.exe fossai key` (stored as `%USERPROFILE%\.fossai\dev-key`; do not lose or publish it) and
build with `-p:FossAiSign=true`. In version 1 a developer key cannot be added to a ready system, so use unsigned packages for trials.
Files inside the package are protected only by CRC-32; the signature covers the manifest.

## Install and remove

```text
pkg install /media/myapp-0.1.0.fpk
pkg list
pkg remove myapp
```

The package registry record is `/var/lib/pkg/<name>.pkg`.
