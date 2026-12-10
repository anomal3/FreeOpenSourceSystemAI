# FossAi.Packages

The package the program runs from.

[API overview](README.md)

_Generated from FossAi.Sdk.xml. Do not edit by hand: run tools/fossai-sdk-installer/docs_tool.py api._

## CurrentPackage

`FossAi.Packages.CurrentPackage`

The `.fpk` package the program was started from: name, version, permissions. The package is found by the path of the main assembly (`/opt/<name>/<name>.dll`) and its record in the registry `/var/lib/pkg/<name>.pkg`. Outside FossAi and outside a package `CurrentPackage.IsInstalled` is `false`.

### Properties

#### `IsInstalled`

Whether the program runs from an installed package.

#### `Name`

Package name (empty outside a package).

#### `Version`

Package version (empty if unknown).

### Methods

#### `HasPermission(string permission)`

Whether the package has been granted a permission (`net`, `files`, `windows`, `devices`, `jit`). A program outside a package (and on Windows) has everything except `jit`, as in the kernel.

**Parameters**

- `permission` - Permission name from the manifest.

**Returns** `true` if the permission is granted.
