# FossAi.Shell

Integration with the desktop shell (tray icon).

[API overview](README.md)

_Generated from FossAi.Sdk.xml. Do not edit by hand: run tools/fossai-sdk-installer/docs_tool.py api._

## TrayIcon

`FossAi.Shell.TrayIcon`

A program's tray icon. **Not supported by the OS yet**: the FossAi desktop has no call for icons of third-party programs, so `TrayIcon.IsSupported` is always `false` and the icon is not shown anywhere. The type exists so that a program can be written once and start showing the icon when the OS learns to (check `TrayIcon.IsSupported`).

### Properties

#### `IsSupported`

Whether this OS can show program icons in the tray.

#### `IsVisible`

Whether the icon is visible on screen (always `false` for now).

#### `Tooltip`

The icon's tooltip.

### Methods

#### `TrayIcon(string tooltip)`

Creates an icon with a tooltip.

**Parameters**

- `tooltip` - Text shown when the pointer hovers over the icon.

#### `Dispose()`

Hides the icon and releases resources.

#### `Hide()`

Hides the icon.

#### `RaiseClick()`

Raises `TrayIcon.Click` (to test your own code without the OS).

#### `Show()`

Shows the icon.

**Returns** `false` if the OS cannot show it.

### Events

#### `Click`

Raised when the icon is clicked (on an OS that supports icons).
