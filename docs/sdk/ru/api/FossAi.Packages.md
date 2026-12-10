# FossAi.Packages

Пакет, из которого запущена программа.

[Обзор API](README.md)

_Сгенерировано из FossAi.Sdk.xml. Не правьте вручную: запустите tools/fossai-sdk-installer/docs_tool.py api._

## CurrentPackage

`FossAi.Packages.CurrentPackage`

Пакет `.fpk`, из которого запущена программа: имя, версия, разрешения. Пакет находится по пути главной сборки (`/opt/<имя>/<имя>.dll`) и его записи в реестре `/var/lib/pkg/<имя>.pkg`. Вне FossAi и вне пакета `CurrentPackage.IsInstalled` равно `false`.

### Свойства

#### `IsInstalled`

Запущена ли программа из установленного пакета.

#### `Name`

Имя пакета (пустое вне пакета).

#### `Version`

Версия пакета (пустая, если неизвестна).

### Методы

#### `HasPermission(string permission)`

Дано ли пакету разрешение (`net`, `files`, `windows`, `devices`, `jit`). Программа вне пакета (и на Windows) имеет всё, кроме `jit` - как в ядре.

**Параметры**

- `permission` - Имя разрешения из манифеста.

**Возвращает** `true`, если разрешение дано.
