# FossAi.Notifications

Уведомления рабочего стола.

[Обзор API](README.md)

_Сгенерировано из FossAi.Sdk.xml. Не правьте вручную: запустите tools/fossai-sdk-installer/docs_tool.py api._

## Toast

`FossAi.Notifications.Toast`

Уведомления рабочего стола FossAi: карточка в правом нижнем углу.

### Методы

#### `Show(string title, string text)`

Показывает уведомление. В FossAi это карточка рабочего стола; на Windows - `Debug.WriteLine` и окно сообщения, если оно доступно.

**Параметры**

- `title` - Заголовок (одна строка).
- `text` - Текст уведомления.

**Возвращает** `true` - показала система FossAi; `false` - заглушка или отказ.
