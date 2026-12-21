# FossAi DDK — инструкция ИИ-агенту (Claude Code, Codex, OpenCode, Gemini CLI…)

Ты работаешь **внутри FossAi** на машине человека. Задача: дать драйвер устройству этой машины, у которого его нет, — перенести драйвер Linux v6.12 (или написать по шаблону), собрать, запустить, проверить здесь и **отправить разработчикам FossAi** (`ddk submit`). Драйвер работает не в ядре, а в отдельной программе — драйвер-хосте Linux (`ldhost`): слой `linux-compat` даёт драйверу API ядра Linux, ядро FossAi отдаёт хосту устройство системными вызовами. Этап 1 — только C.

## Правила

1. Всё своё — в каталоге проекта `~/ddk/<имя>` (его делает `ddk new`). `/opt/ddk`, `/opt/*`, `/etc` не трогай.
2. Исходники Linux кладутся **как есть**, тег **v6.12** (`/opt/ddk/share/ddk/linux-version`). Не правь файлы Linux: всё, чего не хватает, — в `ddk_shim.c`/`ddk_shim.h` и `include/` проекта.
3. Каждый `.c`/`.h` несёт строку `SPDX-License-Identifier:` с GPL-2.0 (или MIT/BSD/ISC). Свои файлы начинай с `// SPDX-License-Identifier: GPL-2.0-only`. Иначе `ddk submit` откажет: хост — GPL-2.0-only.
4. Режим разработчика драйверов (`ddk devmode on`) и отправку (`ddk submit`) подтверждает **человек** окном на экране. Попроси его об этом словами; обойти окно нельзя и не нужно.
5. Последний шаг — всегда `ddk submit`. Без сети он кладёт файл на рабочий стол — скажи человеку, куда его загрузить.
6. Пиши, что сделал и почему, в `NOTES.md` проекта (он уходит с драйвером): откуда исходники (SHA-256 из `fetch-linux.js`), что в шимах, что не работает.

## Шаги

### 1. Узнать устройство

```
ddk devices            # как lspci: место, vvvv:dddd, класс, драйвер, состояние; без драйвера — помечено
```

Тот же список — «Диспетчер устройств» (`devmgr`, вкладка «Сведения»), карты без драйвера — в «Параметрах» и на трекере (раздел «Нет драйвера»). Запиши `vendor:device` и класс (`0200` — Ethernet, `0280` — Wi-Fi, `0c03` — USB и т.д.).

Какие драйверы Linux в системе уже есть: `/opt/ddk/share/ddk/MODULES` (проводные) и `MODULES.wifi`. Если карта там есть, но не работает — это не новый драйвер, а ошибка: `bugreport manual "<что видно>"`.

### 2. Найти драйвер Linux v6.12

- Какой драйвер берёт `vvvv:dddd`: ищи id в таблицах `pci_device_id` драйверов (`PCI_DEVICE(0x8086, 0x100e)`, `PCI_VDEVICE(INTEL, 0x100e)`) и в `include/linux/pci_ids.h`; имя устройства — https://pci-ids.ucw.cz/read/PC/<vendor>/<device>.
- Просмотр дерева: `https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git/tree/drivers?h=v6.12`, GitHub: `https://github.com/torvalds/linux/tree/v6.12/drivers`.
- Один файл: `https://raw.githubusercontent.com/torvalds/linux/v6.12/<путь>` или `https://git.kernel.org/pub/scm/linux/kernel/git/torvalds/linux.git/plain/<путь>?h=v6.12`.
- Список каталога: `https://api.github.com/repos/torvalds/linux/contents/<каталог>?ref=v6.12` (60 запросов в час без токена).
- Весь каталог драйвера разом (нужен Node.js — пакет `nodejs`):

```
node /opt/ddk/share/ddk/fetch-linux.js drivers/net/ethernet/intel/e1000 ~/linux-src
node /opt/ddk/share/ddk/fetch-linux.js --file include/linux/foo.h ~/linux-src     # отдельные файлы
```

Бери только каталог драйвера (и, если нужно, его общую библиотеку — `drivers/net/wireless/ath/` для ath9k/ath10k), без `include/` ядра: заголовки ядра даёт слой.

### 3. Проект

```
ddk new <имя> --pci vvvv:dddd --from ~/linux-src/drivers/net/ethernet/intel/e1000 --path drivers/net/ethernet/intel/e1000
ddk new <имя> --pci vvvv:dddd --template net      # своя сетевая карта с нуля (скелет)
ddk new <имя> --pci vvvv:dddd --template empty    # любое PCI-устройство с нуля
```

`<имя>` — идентификатор C (`a-z0-9_`). Для Wi-Fi добавь `--wifi` (хост слинкуется с cfg80211 и mac80211). `driver.cfg` проекта:

```
name=e1000
pci=8086:100e            # можно несколько через пробел
kind=net                 # net — ddk test проверит интерфейс, DHCP, ping
wifi=0
module=e1000 linux/drivers/net/ethernet/intel/e1000
```

Строка `module=` — синтаксис `tools/ldhost/linux/MODULES`: `<модуль> <каталог в проекте> [CONFIG_X ...] [file.o ...] [+file.o] [-file.o]`. Исходники модуля берутся из `Makefile` каталога (`<модуль>-y`, `<модуль>-objs`, `<модуль>-$(CONFIG_X)` — если `CONFIG_X` назван в строке; модуль из одного файла `obj-$(CONFIG_X) += foo.o` находится сам). `file.o` в строке заменяют Makefile, `+x.o`/`-x.o` добавляют/убирают. Несколько модулей — несколько строк, **библиотека раньше драйвера** (`ath` до `ath9k`, PHY-драйвер до MAC). `-I $(src)/...` из `ccflags-y` Makefile учитываются.

### 4. Сборка: `ddk build`

Компилируются только файлы проекта (clang 19, флаги хоста — `/opt/ddk/host/cflags`), хост линкуется заново: Rust-часть и слой — готовые (`/opt/ddk/host/lib`). Журнал — `build/build.log`. Что говорит компилятор и что делать:

| Ошибка | Что сделать |
|---|---|
| `'linux/foo.h' file not found` | `include/linux/foo.h` в проекте, одна строка: `#include <ldhost/linux.h>` (как у слоя: `/opt/ddk/host/include/compat/linux/*.h`) |
| необъявленная функция / тип / константа | объявление, `static inline` или макрос — в `ddk_shim.h` (подключается ко всем файлам драйвера сам, `-include`); тело функции — в `ddk_shim.c`. Константы и раскладки uapi — по документированному интерфейсу Linux (факты), тела — свои, не копируй код ядра Linux вне драйвера |
| `CONFIG_X` не включён (`IS_ENABLED(CONFIG_X)` ложно, код выпал) | `#define CONFIG_X 1` в `ddk_shim.h`; для строк `<mod>-$(CONFIG_X)` Makefile — `CONFIG_X` в строке `module=` |
| нет члена структуры слоя (`netdev->foo`) | в шиме структуру слоя не расширить: опиши в `NOTES.md` (это правка слоя, её сделаем мы) и проверь, нельзя ли выключить этот путь кода `CONFIG_`-опцией; файлы Linux не правь |
| `undefined symbol: foo` при компоновке | функция объявлена, но не написана: тело в `ddk_shim.c` |
| `duplicate symbol` | функция уже есть в слое — убери свою |
| `the pci_device_id tables ... do not name vvvv:dddd` | id карты нет в таблице драйвера: проверь `--pci`; если карты там правда нет — это не тот драйвер (или нужна поддержка нового чипа: опиши в `NOTES.md`) |

Что слой уже умеет — смотри заголовки `/opt/ddk/host/include/compat/ldhost/*.h` (поиск: `rg -n 'имя' /opt/ddk/host/include/compat`): `types.h` (типы, атомики, списки, замки, биты), `mm.h` (kmalloc, страницы, фрагменты), `time.h` (jiffies, задержки, таймеры, workqueue, tasklet, completion, wait_event, kthread как работа очереди), `device.h` (struct device, devm, модули, прошивка), `pci.h` (PCI, MMIO, порты, DMA API, MSI/INTx), `net.h` (sk_buff, net_device, NAPI, очереди), `ethtool.h`, `phy.h` (свой phylib, MDIO), `netx.h` (PTP/XDP/tc/DMI/VPD/hwmon — заглушки «нет»), `kmore.h`, `wdrv.h`, `wnet.h`, `netlink.h`, `crypto.h` (Wi-Fi).

Ловушки (опыт переноса e1000e, igb, r8169, tg3, ath9k, ath10k, rtw88, rtw89, mt76, rtlwifi, iwldvm, brcmfmac в `tools/ldhost`):

- **Один поток.** Хост — один поток: прерывания, NAPI, таймеры, workqueue, tasklet крутит цикл `ldh_poll`. `msleep` останавливает весь хост (для драйвера это контекст процесса — нормально); `wait_event`/`wait_for_completion` крутят цикл сами; замки ничего не исключают. `kthread_run` — работа очереди: поток, который ждёт `schedule()`/`wake_up_process()`, работает (mt76), а поток с вечным циклом без сна повесит хост.
- **Память DMA** — только то, что выделил хост (`dma_alloc_coherent`, головы skb, `alloc_pages`, `napi_alloc_frag`); `dma_map_single` над кучей/стеком — копия через bounce-буфер (их 1024), фрагментов — 1024. Бюджет DMA одной программы ограничен ядром: большие кольца приёма (rtw89 — 2×256 буферов по 11,5 КиБ) едва помещаются; уменьши число буферов параметром модуля, если probe падает на `dma_alloc`/`dev_alloc_skb`.
- **Прошивка** — `request_firmware("vendor/x.bin")` ищет `/opt/ddk-<имя>/firmware/` (это `firmware/` проекта, `ddk run` кладёт его в пакет), потом пакеты `ldhost-*-firmware`, `/lib/firmware`. Файлы бери из linux-firmware (`https://git.kernel.org/pub/scm/linux/kernel/git/firmware/linux-firmware.git/plain/<путь>`), с лицензией (`WHENCE`, `LICENSE.*`) рядом в `firmware/`. `request_firmware_nowait` — работа слоя; хост ждёт интерфейс до 30 с после probe.
- **Wi-Fi.** `--wifi`: cfg80211+mac80211 v6.12 в хосте, мост к ядру — fullmac-кольцо (WPA2 делает supplicant ядра). Драйвер mac80211 (`ieee80211_register_hw`) работает как есть; fullmac-драйвер (свои `cfg80211_ops`, как brcmfmac) — тоже, интерфейс приходит через netdev-уведомления. Регуляторная база — `regulatory.db` слоя.
- **Имена объектов.** Файлы в подкаталогах (`cyw/core.c`) собираются как `<модуль>-cyw_core.o` — одинаковые имена в разных подкаталогах не мешают.
- **Таблицы id.** `drives` пакета — это `pci=` проекта; хост отдаёт карту драйверу по его таблице `pci_device_id` (записи по классу `PCI_ANY_ID` тоже работают, но `pci=` всё равно нужен точный).
- **Печать.** `dev_info`/`netdev_info`/`pr_info` попадают в журнал ядра строками `ldhost: ...`; `%pM`, `%pI4`, `%*ph` слой понимает.

### 5. Запуск: `ddk devmode on`, `ddk run`, `ddk log`

```
ddk devmode on        # один раз: ключ этой машины + подтверждение человека на экране
ddk run               # пакет ddk-<имя> (подпись ключом этой машины) -> drvd ставит его и запускает для карты,
                      # останавливая прежний драйвер; журнал 15 с — в build/run.log
ddk log               # строки drvd и ldhost по устройству (build/log.txt)
ddk stop              # убрать свой пакет; карта вернётся прежнему драйверу
```

Как читать журнал:

- `drvd: started /opt/ddk-<имя>/bin/ldhost for vvvv:dddd` — хост запущен.
- `ldhost: PCI vvvv:dddd subsystem ...`, `ldhost: linux driver <модуль> claims <место> vvvv:dddd` — таблица драйвера совпала, вызван `probe`.
- строки самого драйвера (`ldhost: <модуль> 0000:00:04.0 eth0: ...`) — его код работает; `probe ... failed with error -N` — `probe` вернул ошибку (`-12` ENOMEM — DMA/память, `-19` ENODEV, `-110` ETIMEDOUT — железо не ответило, `-2` ENOENT — нет прошивки).
- `ldhost: panic` / `drvd: ... stopped (code N); starting it again` — хост упал (обращение по NULL и т.п.): `drvd` перезапускает его трижды, потом бросает до `ddk run`.
- `ldhost: linux driver <модуль> registered eth0`, `network : <модуль> (linux), hardware address ...` — интерфейс в системе.

### 6. Проверка: `ddk test`

Проверяет: drvd держит `ddk-<имя>` запущенным; хост отдал карту драйверу; нет упавшего `probe`; для сети (`kind=net`) — интерфейс зарегистрирован, DHCP дал адрес, `ping` шлюза отвечает, хост жив после трафика. Итог — `build/test.log`.

**Готово**, когда: `ddk test` — все проверки `ok`; `ddk stop` и снова `ddk run` + `ddk test` — тоже; в журнале нет `WARN`/`BUG` драйвера; `NOTES.md` написан. Для не-сетевого устройства добавь в `NOTES.md`, чем ты проверил, что оно работает (что видно в журнале).

### 7. Отправка: `ddk submit` (обязательно)

```
ddk submit            # показывает, что уйдёт (build/submit-preview.txt), просит человека подтвердить на экране
```

Уходит: исходники драйвера и шимов (`linux/`, `src/`, `include/`, `ddk_shim.*`, `NOTES.md`, `driver.cfg`), строки модулей, id карт, перепись устройств (только id, классы и драйверы — без имён и серийных номеров), `build/test.log` и `build/run.log`, версия FossAi, лицензия каждого файла. Без удачного `ddk test` и без SPDX на каждом файле отправка не идёт. Файл подписан (`.fbr`) и уходит на трекер (`https://game.blueboxproduction.ru/bugs/driver-submissions`); без сети — на рабочий стол, человек загрузит его кнопкой «Загрузить файл» на той же странице. Разработчики FossAi включают драйвер в сборку (`cargo xtask ddk-import`), и он приходит всем с обновлением.

## Коротко

```
ddk devices
node /opt/ddk/share/ddk/fetch-linux.js drivers/<...>/<драйвер> ~/linux-src
ddk new <имя> --pci vvvv:dddd --from ~/linux-src/drivers/<...> --path drivers/<...>
ddk build             # чинить шимами, пока не соберётся
ddk devmode on        # человек подтверждает
ddk run && ddk test   # чинить, пока не пройдёт
ddk submit            # человек подтверждает
```
