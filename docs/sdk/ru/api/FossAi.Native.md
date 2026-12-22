# FossAi.Native

Сырые вызовы ядра (нестабильно).

[Обзор API](README.md)

_Сгенерировано из FossAi.Sdk.xml. Не правьте вручную: запустите tools/fossai-sdk-installer/docs_tool.py api._

## Syscall

`FossAi.Native.Syscall`

Сырой вызов ядра FossAi - аналог `DllImport` к системной библиотеке.

**Нестабильно.** Номера и смысл аргументов принадлежат ядру (`crates/user-abi`) и меняются вместе с ним; пользуйтесь этим, только если нужного нет в `FossAi.*`, и сверяйтесь с `FossAiRuntime.ApiVersion` и версией ОС. Адреса (указатели) передать нельзя: среда не показывает C# адресов памяти, только числа.

На настоящем .NET (`FossAiRuntimeKind.CoreClr`) вызов идёт через шлюз SDK `libfossai.so`, который пропускает только вызовы самого SDK (`SYS_NOTIFY`, `SYS_SYSTEXT`, `SYS_CLIPBOARD`).

### Методы

#### `Invoke(int number, long a0, long a1, long a2)`

Вызывает системный вызов `number` с тремя числовыми аргументами.

**Параметры**

- `number` - Номер вызова (`user_abi::SYS_*`).
- `a0` - Первый аргумент.
- `a1` - Второй аргумент.
- `a2` - Третий аргумент.

**Возвращает** Ответ ядра (отрицательное значение - код ошибки `user_abi::ERR_*`).

**Исключения** `PlatformNotSupportedException` - Программа работает не в FossAi.

**Исключения** `UnauthorizedAccessException` - На настоящем .NET: шлюз SDK не пропускает этот вызов.

#### `TryInvoke(int number, out long result, long a0, long a1, long a2)`

То же, но вне FossAi возвращает `false` вместо исключения.

**Параметры**

- `number` - Номер вызова.
- `result` - Ответ ядра.
- `a0` - Первый аргумент.
- `a1` - Второй аргумент.
- `a2` - Третий аргумент.

**Возвращает** `true`, если вызов выполнен и `result` действителен.
