# FossAi.Notifications

Desktop notifications.

[API overview](README.md)

_Generated from FossAi.Sdk.xml. Do not edit by hand: run tools/fossai-sdk-installer/docs_tool.py api._

## Toast

`FossAi.Notifications.Toast`

FossAi desktop notifications: a card in the bottom-right corner.

### Methods

#### `Show(string title, string text)`

Shows a notification. In FossAi it is a desktop card; on Windows it is `Debug.WriteLine` plus a message box, if available.

**Parameters**

- `title` - Title (a single line).
- `text` - Notification text.

**Returns** `true` if FossAi showed it; `false` for the stub or a refusal.
