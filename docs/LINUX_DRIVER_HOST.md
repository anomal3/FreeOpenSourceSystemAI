# Драйвер-хост Linux (`ldhost`)

Решение владельца (11.12.2026): драйверы Linux запускаются **в отдельном процессе пользовательского пространства**, а не в нашем ядре. Образец - DDE Linux в Genode и rump-ядра NetBSD. Статус: этапы 1-3 сделаны - в процессе `ldhost` работает **настоящий драйвер `e1000` из Linux v6.12** (исходники без правок, `tools/ldhost/linux`) поверх своего слоя `linux-compat` (`tools/ldhost/compat`), сценарий `ldhost-e1000` (11.12); дальше - остальные сетевые драйверы, USB, Wi-Fi (`mac80211`), устройства платы, см. раздел 7 и [ROADMAP.md](../ROADMAP.md).

Зачем так:

- **Лицензии не смешиваются.** Ядро Linux - `GPL-2.0-only`, FossAi - `GPL-3.0`; они несовместимы в одной программе. Хост - отдельная программа под `GPL-2.0-only`, говорит с ядром FossAi только системными вызовами (граница процесса, как у любой программы).
- **Можно брать любые драйверы** вместе с `mac80211`/`cfg80211`, а не только MIT/ISC-драйверы (план 09.12, раздел «Драйверы из Linux»).
- **Падение драйвера не роняет систему.** Процесс снимается, ядро забирает всё, что он держал, `drvd` запускает хост снова.
- Всё, что работает через хост, помечается `origin = linux-layer` (перепись устройств, отчёт об ошибках, Диспетчер устройств - уже умеют, 11.12): по этому списку потом пишутся родные драйверы.

Чего хост **не** делает: не ускоряет и не заменяет родные драйверы. Устройство, которое ядро ведёт само (e1000 на настоящей машине), `drvd` хосту не отдаёт: `drvd` занимается только устройствами «драйвера нет».

## 1. Схема

```text
 ядро FossAi (GPL-3.0)                          процесс ldhost (GPL-2.0-only)
 ┌───────────────────────────┐                  ┌──────────────────────────────────┐
 │ net:: стек (ARP/IP/TCP)   │                  │ код драйвера Linux (C, GPL-2.0)  │
 │   Card = HostedNic        │◄── кольцо rx/tx ─►│   e1000_main.c, e1000_hw.c ...   │
 │   (net/ldhost.rs)         │  (общая DMA-память)│ слой linux-compat (tools/ldhost/ │
 │                           │                  │   compat: kmalloc, request_irq,  │
 │ user/driver.rs            │◄─ системные вызовы┤   dma_alloc_coherent, napi, skb) │
 │  DEVICE_OPEN/MAP/WAIT     │                  │ ядро хоста (Rust): кольцо, цикл, │
 │  DMA_ALLOC/CONFIG/NETDEV  │                  │   журнал, таймеры, очередь работ │
 └───────────▲───────────────┘                  └──────────────────────────────────┘
             │ запуск, перезапуск
        drvd (служба) ── пакет ldhost-1.0.fpk (подпись, право `devices`, поле `drives`)
```

Запуск: `drvd` видит в переписи устройство без драйвера, находит пакет, который называет его в `drives`, `pkg` проверяет подпись и право `devices`, `drvd` запускает `driver` пакета с `vendor:device место`. Всё это существовало до хоста (веха «драйверы по VID:PID», Д1-Д4, `edudrv`); хост - ещё одна программа в этой цепочке.

**Процесс на устройство или на класс.** Этап 2 - один процесс `ldhost` на одну PCI-функцию (место в `MAX_DEVICES = 2` у программы; жёсткий предел ядра - `SLOTS = 4` драйверов-программ одновременно). Для Wi-Fi (этап 3) хост общий на класс: `cfg80211`/`mac80211` - один набор глобальных структур на все карты, и держать его копией на карту незачем; тогда хост берёт несколько функций (`MAX_DEVICES` придётся поднять) или несколько потоков одного процесса. Решается на этапе 3, когда будет что мерить.

## 2. Что ядро даёт процессу

Цепочка уже была (вызовы 68-71, `crates/kernel/src/user/driver.rs`); этап 2 добавил два вызова (и действие `NETDEV_DOORBELL`) и поднял предел DMA.

| Вызов | Номер | Что делает | Статус |
|---|---|---|---|
| `SYS_DEVICE_OPEN` | 68 | Занять PCI-функцию по `vendor:device` (не занятую встроенным драйвером). Включает bus master, выбирает MSI или линию INTx. Только право `devices` (подписанный пакет). | было |
| `SYS_DEVICE_MAP` | 69 | Отобразить BAR (память, некешируемо, до 16 МиБ) в процесс. С `DEVICE_MAP_SIZE` (бит 16 номера BAR) - только размер BAR памяти, без отображения (`pci_resource_len` слоя). | было; размер - **11.12, этап 3** |
| `SYS_DEVICE_WAIT` | 70 | Ждать прерывания (MSI или INTx) с таймаутом; для INTx ядро гасит линию и вновь открывает при следующем ожидании. Возвращает число пришедших. | было |
| `SYS_DMA_ALLOC` | 71 | Физически непрерывная, некешируемая, обнулённая память; физический адрес возвращается программе. Предел на программу `MAX_DMA_BYTES` - с 64 до 512 КиБ (этап 2), с 512 КиБ до **1 МиБ** (этап 3: `e1000` Linux держит 256 буферов приёма по 2 КиБ; на стенде хост берёт 640 КиБ вместе с кольцом сети). | предел изменён |
| `SYS_DEVICE_CONFIG` | 105 | Чтение/запись конфигурационного пространства PCI (1/2/4 байта, 0..255) занятой функции. Запись в BAR (0x10-0x27) и ROM (0x30-0x33) отказ `ERR_PERMISSION`; `Status` стирается только явной записью единиц. | **новое** |
| `SYS_NETDEV` | 106 | Сделать занятую функцию сетевым интерфейсом системы: кольцо в DMA-памяти программы (физический адрес из `SYS_DMA_ALLOC`), только root. | **новое** |

**Безопасность - что есть и чего нет.**

- Право `devices` есть только у подписанного пакета (`pkg`); `SYS_NETDEV` дополнительно требует uid 0. Устройство, занятое встроенным драйвером или другой программой, не отдаётся (`ERR_EXISTS`).
- Всё, что процесс взял, освобождается на пути выхода, в том числе у снятого за отказ: сначала `SYS_NETDEV`-интерфейс отключается (`net::ldhost::detach` - карта отвечает `Stopped`, кольцо больше не читается), потом устройству выключается bus master и MSI, потом снимаются отображения, и только потом память DMA возвращается в окно (`Program::release_devices`).
- **IOMMU ядро не настраивает.** Устройство с bus master пишет по любому физическому адресу - процесс с `devices` равен ядру по силе. Хост не добавляет защиты от враждебного драйвера, он защищает от **ошибок** драйвера в процессорном коде (разыменование, переполнение, взаимная блокировка - падает процесс, а не ядро), но не от ошибки в программировании устройства (DMA на чужой адрес). Настоящая изоляция - VT-d/AMD-Vi на машинах, где они есть: таблицы на устройство, отображение только буферов `SYS_DMA_ALLOC`; для QEMU - `-device intel-iommu`. Это отдельная задача (в ROADMAP она войдёт в этап 3).
- DMA до 4 ГиБ или выше: окно DMA ядра выделяется одним куском при первом запросе; требование «32 бита» (старые карты, `dma_set_mask(DMA_BIT_MASK(32))`) выполняется, пока окно ниже 4 ГиБ, и **ядро этого не проверяет**. До первого драйвера, которому это важно (этап 3), нужен аргумент `SYS_DMA_ALLOC` «максимальный физический адрес» и выделение окна ниже порога.
- BAR в пространстве портов ввода-вывода (`SYS_DEVICE_MAP` отказывает, как и раньше): нужны вызовы `ioperm`-типа (или отображение через порты ядра) для карт, у которых регистры только в I/O (старые e100, часть звуковых). e1000 доступен через память, поэтому этап 2 без них.
- MSI-X (таблица в BAR, векторов много) не поддержан: драйвер получает MSI или INTx. Для `iwlwifi`/`nvme`-подобных нужна доставка нескольких векторов (несколько мест `SLOTS` на одно устройство).

**IPC с ядром: сетевой интерфейс** (этап 2, `net/ldhost.rs`, константы `NETRING_*` в `user-abi`).

- Кольцо - буфер `SYS_DMA_ALLOC` (135168 байт): страница заголовка, затем 32 слота по 2048 байт на приём (карта→ядро) и 32 на передачу (ядро→карта). Заголовок: магия `LDN1`, номер драйвера, MAC, линк, скорость и четыре индекса (rx head/tail, tx head/tail), каждый пишет только одна сторона. Слот: `u16` длина, кадр с 4-го байта.
- Ядро находит **свою** карту памяти буфера по физическому адресу (в `Program::dma`), адресам процесса не верит.
- Передача: стек зовёт `HostedNic::send` - кадр в слот, индекс, звонок хосту (`user::driver::kick` будит `SYS_DEVICE_WAIT` как прерывание). Приём: хост кладёт кадры в слоты, двигает индекс и звонит ядру (`SYS_NETDEV`, действие `NETDEV_DOORBELL` - будит задачу сети; `Card::interrupts() = true`). Без звонка (первая версия: задача опрашивала кольцо раз в 5 мс) приём шёл по кадру на оборот планировщика: 576044 байта за 1569 мс (358 КиБ/с). Со звонком и с замедлением прерываний карты (`ITR` = 1 мс, как у драйвера Linux с динамическим замедлением) - 88 мс (6392 КиБ/с); родной `e1000e` ядра на том же стенде - 35 мс (16072 КиБ/с).
- Ядро видит обычную `Card`: DHCP, ping, TCP, «Сетевые подключения» работают без изменений. Имя карты `e1000 (linux)`; перепись называет так драйвер и по нему даёт `origin = linux-layer`.
- Смерть хоста: интерфейс остаётся мёртвым (нет кабеля, трафик не идёт); `drvd` через 1 с запускает хост снова, и новый интерфейс **заменяет** мёртвый того же драйвера (`net::attach_usb`: имя `...(linux)`).

**Дальше (этапы 3-4), та же схема «кольцо + звонок»:** блочное устройство (кольцо запросов, как virtio-blk, в ядре - `BlockDevice`), звук (кольцо PCM как у `SYS_SOUND`), **Wi-Fi: `cfg80211`-мост** - хост содержит `cfg80211`/`mac80211` Linux, а ядру выдаёт то, что ему нужно от радио (`wifi::pc`: сканирование, подключение, ключи, кадры данных); сам стек WPA - наш (`crates/wpa`), `mac80211` с драйвером даёт радио и обработку 802.11. Видео (DRM, KMS/GEM) - отдельный разговор: общая память с экраном ядра и `ioctl`-подобный канал; сейчас живёт `display/nvidia*` и `linux/drm`.

## 3. Что нужно эмулировать из ядра Linux

Список составлен по e1000 (минимум этапа 3) и расширяется по тому, что просят следующие драйверы. Источник правды - исходник драйвера выбранного тега; недостающее заводится по ошибке компоновки, как делает DDE Linux.

| Группа | Функции | Как делает хост |
|---|---|---|
| Память | `kmalloc/kzalloc/kfree`, `vmalloc/vzalloc`, `kcalloc`, `devm_*`, `get_free_pages` | куча процесса; `kzalloc(GFP_ATOMIC)` - та же куча |
| DMA | `dma_alloc_coherent/free`, `dma_map_single/unmap`, `dma_set_mask`, `pci_*` | `SYS_DMA_ALLOC` + таблица «виртуальный-физический»; `dma_map_single` над кучей - копия через bounce-буфер DMA (пока нет IOMMU) |
| PCI | `pci_enable_device`, `pci_set_master`, `pci_request_regions`, `pci_iomap`/`ioremap`, `pci_read/write_config_*`, `pci_find_capability`, `pci_enable_msi` | `SYS_DEVICE_OPEN/MAP/CONFIG` |
| Прерывания | `request_irq/free_irq`, `disable_irq`, `synchronize_irq`, `local_irq_*` | поток хоста спит в `SYS_DEVICE_WAIT` и вызывает обработчик; «запрет прерываний» - мьютекс хоста |
| Синхронизация | `spinlock_t`, `mutex`, `rw_semaphore`, `completion`, `atomic_*`, `rcu` (упрощённо), `wait_queue` | фьютексы процесса (`SYS_FUTEX_*`) и атомики |
| Отложенная работа | `workqueue` (`schedule_work`, `queue_delayed_work`), `tasklet`, `timer_list`, `hrtimer`, `msleep/udelay/usleep_range`, `jiffies/HZ` | потоки процесса (`SYS_THREAD_CREATE`), список таймеров, `uptime_ms` |
| Сеть | `net_device`, `netdev_ops`, `alloc_etherdev`, `register_netdev`, `sk_buff` (`alloc_skb`, `skb_put`, `skb_reserve`), `napi_struct` (`netif_napi_add`, `napi_schedule/complete`), `netif_*_queue`, `ethtool_ops` (только заглушки) | `net_device` - структура хоста; `register_netdev` = `SYS_NETDEV`; `skb` над буфером из кучи; `napi_poll` зовётся из цикла хоста |
| Прошивка | `request_firmware`, `release_firmware` | чтение файла из `/opt/<пакет>/lib/firmware` (как у `ath12kfw`) |
| Журнал | `printk`, `dev_err/info/warn`, `pr_*`, `WARN_ON/BUG_ON` | журнал процесса (`println`) |
| Шина и модель устройств | `module_init`, `module_pci_driver`, `struct pci_driver`/`pci_device_id`, `MODULE_*`, `EXPORT_SYMBOL` | таблица драйверов хоста; `probe` зовётся с найденной функцией; `MODULE_*` - пустые |
| Прочее | `ktime_get`, `get_random_bytes`, `jiffies_to_msecs`, `ether_addr_*`, `crc32`, bitops, `container_of`, `list_head`, `likely/unlikely` | свои реализации и заголовки |

**Этап 3 (11.12): всё из таблицы сделано** в `tools/ldhost/compat` (подробно - `tools/ldhost/README.md`), кроме двух вещей: `request_firmware` отвечает `-ENOENT` (у рантайма хоста пока нет вызовов файлов), порты ввода-вывода (`inb/outl`) не работают (нет системного вызова; см. раздел 6). Вместо потоков - один поток и цикл `ldh_poll` (обработчики прерываний, NAPI, таймеры, workqueue, tasklet по очереди), вместо фьютексов - замки, которые ничего не исключают: исключать нечего. Около 240 функций в `compat/src/*.c`, около 170 `static inline` и около 1100 макросов-функций в заголовках (вместе ~1500 имён API ядра Linux); 9 заголовков слоя (`compat/include/ldhost/*.h`) и ~130 однострочных `linux/*.h`, `asm/*.h`, `net/*.h`.

Для Wi-Fi дальше: `cfg80211_ops`, `wiphy`, `ieee80211_hw`, `ieee80211_ops`, `rfkill`, `regulatory`, `nl80211` (внутри хоста вместо netlink - вызовы), `crypto` (AES-CCM/GCM, нужны `mac80211` без аппаратного шифрования). Для видео - `drm_*`, `ttm`, `dma_buf`, `i2c` для DDC.

## 4. Как собирается драйвер Linux (сделано на этапе 3)

1. **Исходники драйвера лежат в репозитории**, неизменённые и только нужные: `tools/ldhost/linux/<путь как в Linux>` (`drivers/net/ethernet/intel/e1000/*`), тег - `tools/ldhost/linux/VERSION` (`v6.12`), лицензия - `tools/ldhost/linux/COPYING` и `tools/ldhost/LICENSE` (GPL-2.0), SHA-256 файлов - `tools/ldhost/linux/README.md`. Решение владельца 11.12 (план этапа 2 «скачивать в `build/`» отменён: без сети сборка не воспроизводилась бы). Какие модули собираются - `tools/ldhost/linux/MODULES` (`<модуль> <каталог> [CONFIG_X ...]`); исходники модуля xtask берёт из `Makefile` каталога, как Kbuild (`<модуль>-y`, `<модуль>-objs`, `<модуль>-$(CONFIG_X)`).
2. **Заголовки - свой слой** `tools/ldhost/compat/include` (GPL-2.0-only, написан заново по интерфейсу: имена, сигнатуры и номера uapi - факты, тела свои). `ldhost/*.h` - девять тематических файлов (`types`, `mm`, `time`, `device`, `pci`, `net`, `ethtool`, `host`, `linux`); каждый `linux/*.h`, `asm/*.h`, `net/*.h` - однострочник `#include <ldhost/linux.h>`, так что драйвер видит весь слой, что бы он ни включал. Чего нет - ошибка компиляции, и недостающее дописывается (раздел 7). Настоящие заголовки ядра не берутся.
3. **Компилятор - наш clang** с флагами программ системы (`freeos_cc::compile_flags`: цель, `-ffreestanding`, `-fPIE`, канарейки) плюс `-std=gnu11 -nostdinc -fno-strict-aliasing -fwrapv -fno-common -fno-delete-null-pointer-checks -D__KERNEL__ -DKBUILD_MODNAME=... -DLDH_MODULE=...`; код драйвера - с `-w` (это чужой код фиксированного тега), код слоя - с `-Wall`. `xtask/src/ldhost_c.rs` собирает всё в `target/ldhost/c/<цель>/<профиль>/libldhost_linux.a` (пересборка изменённого, параллельно; изменённый заголовок пересобирает всё) и порождает таблицу `module_init` (`modules.c`: `module_init(fn)` слоя определяет `ldh_module_init_<модуль>`). `tools/ldhost/build.rs` линкует архив в `ldhost` целиком. `cargo xtask check` компилирует C под обе архитектуры.
4. Результат - тот же пакет `ldhost-1.0.fpk` (подпись, `devices`, `drives = 8086:100e`, `share/licenses/ldhost/LICENSE`). Исходники хоста и драйверов - в этом же репозитории (`tools/ldhost`), их и предлагает GPL-2.0.

**Как хост выбирает драйвер и ведёт его** (`tools/ldhost/src/main.rs`): `module_init` всех модулей (они регистрируют `pci_driver`, как при загрузке Linux) -> `ldh_pci_claims(vendor, device)` по таблицам `pci_device_id` -> `SYS_DEVICE_OPEN` -> `ldh_pci_probe` (слой строит `pci_dev` из конфигурации: id, класс, ревизия, BAR с размерами, capabilities; зовёт `probe` драйвера) -> первый `net_device`, зарегистрированный драйвером, -> кольцо сети с номером драйвера (`RING_DRIVERS`) -> `dev_open` (`ndo_open`, `ndo_set_rx_mode`) -> `SYS_NETDEV`. Цикл: `SYS_DEVICE_WAIT` -> `ldh_poll` (обработчики, NAPI с бюджетом не больше свободных мест кольца ядра, таймеры, работы) -> кадры ядра в `ndo_start_xmit` (не больше 32 неосвобождённых `sk_buff`) -> звонок ядру. Линк и скорость (`get_link_ksettings` драйвера) - в заголовок кольца после каждого оборота.

**Что не проверено на момент записи:** `asm goto`, `static_call`, `__percpu` реальных подсистем (`iwlwifi`, `mac80211`) - у `e1000` их нет; размер хоста с `mac80211`; MSI-X.

## 5. Лицензирование

| Что | Лицензия | Где |
|---|---|---|
| Ядро FossAi, `user-abi`, `user_progs`, остальные программы | GPL-3.0 | как раньше |
| `tools/ldhost` (хост, его рантайм `rt`, `compat`, будущие драйверы Linux) | **GPL-2.0-only** | `tools/ldhost/LICENSE`, `tools/ldhost/README.md`; в каждом файле `SPDX-License-Identifier: GPL-2.0-only` |
| Исходники драйверов Linux | GPL-2.0-only (как в теге) | `tools/ldhost/linux/` - неизменённые, только нужные каталоги, тег в `VERSION`, `COPYING` ядра (11.12) |

Граница лицензий - **системные вызовы**: ядро FossAi и хост общаются через `SYS_*`, код друг друга не линкуют. Номера вызовов и раскладка кольца - описание интерфейса (факты): для программ FossAi они записаны в `crates/user-abi`, для хоста - числами в `tools/ldhost/rt/src/abi.rs` («ABI ядра FossAi, номера стабильны»).

**Решено (11.12, решение владельца): FossAi остаётся GPL-3.0-only, у хоста свой рантайм (вариант «б»).** Раньше `ldhost` собирался как бинарник пакета `user-progs` и линковался с `user_progs` и `user-abi` (GPL-3.0); с кодом драйверов Linux (GPL-2.0-only) такой бинарник был бы несовместим. Теперь:

- `tools/ldhost` - отдельное рабочее пространство Cargo (`tools/ldhost/Cargo.toml`, свой `Cargo.lock`), `license = "GPL-2.0-only"`; из `crates/user-progs/Cargo.toml` бинарник убран.
- `tools/ldhost/rt` (`ldhost-rt`, GPL-2.0-only, написан заново, а не скопирован): вход `ldhost_rt_entry` с самоперемещением PIE, паника, `__stack_chk_fail`, сырые системные вызовы по номерам, куча, журнал, вызовы драйвера (`SYS_DEVICE_OPEN/MAP/WAIT/CONFIG`, `SYS_DMA_ALLOC`, `SYS_NETDEV`, сон и время); свой компоновочный сценарий `ldhost.ld`.
- Зависимости хоста: только `ldhost-rt` и сторонние крейты под MIT/Apache-2.0 (`linked_list_allocator`). Крейт FossAi под GPL-3.0 туда добавлять нельзя.
- Сборка: `xtask/src/build.rs`, `build_ldhost` (отдельный запуск cargo, каталог `target/ldhost`, флаги программ со своим сценарием и входом); пакет `ldhost-1.0.fpk` собирается как раньше (`package::ldhost_driver`).

## 6. Что сделано и что осталось

**Этап 3 (11.12).**

- `tools/ldhost/compat` - слой `linux-compat` (GPL-2.0-only): заголовки и реализация (`printk.c`, `lib.c`, `mm.c`, `dma.c`, `pci.c`, `sched.c`, `net.c`, `skbuff.c`, `ethtool.c`), состав и модель исполнения - `tools/ldhost/README.md`.
- `tools/ldhost/linux` - `e1000` из Linux v6.12 без правок; `MODULES`; `xtask/src/ldhost_c.rs` - сборка C; `tools/ldhost/build.rs` - компоновка.
- Rust-часть хоста: `src/linux.rs` (шов со слоем), `src/dma.rs` (память DMA для слоя), `src/clock.rs` (`udelay`, `ktime` по TSC/`cntvct`), `src/main.rs` (выбор драйвера по таблице, probe, кольцо, цикл). **Ручной `e1000.rs` удалён**: настоящий драйвер его полностью заменил (кольцо 256 дескрипторов вместо 16, NAPI, динамический ITR, watchdog линка). Он есть в истории git (`1dd076cf`).
- Ядро: `SYS_DEVICE_MAP` с `DEVICE_MAP_SIZE` (размер BAR), `MAX_DMA_BYTES` 1 МиБ, номера колец `NETDEV_DRIVER_E1000E/IGB/IGC/R8169` (2-5) и их имена `<драйвер> (linux)`; перепись (`devnames`) относит любое `<имя> (linux)` к `linux-layer`.
- Сценарий `ldhost-e1000` ждёт строк самого драйвера Linux (`e1000: Intel(R) PRO/1000 Network Driver` из `module_init`, `e1000 0000:00:04.0 eth0: (PCI:33MHz:32-bit) 52:54:00:12:34:56` и `... Intel(R) PRO/1000 Network Connection` из `e1000_probe`, `e1000: eth0 NIC Link is Up 1000 Mbps Full Duplex, Flow Control: RX` из `e1000_watchdog`). Скорость приёма на стенде: 576044 байта по HTTP за 51-65 мс (8,6-11 МиБ/с; замена на Rust этапа 2 - 88 мс, родной `e1000e` ядра - 35 мс). Первая версия без учёта места в кольце ядра давала 1516 мс: бюджет NAPI 64 больше 32 мест кольца, лишние кадры терялись, TCP ждал повторов - бюджет теперь не больше свободных мест.

**Не сделано.**

1. Порты ввода-вывода (`inb/outl`): нужен вызов «доступ к I/O BAR занятого устройства» (ядро проверяет порт по BAR). `e1000` на 82540/82544/82545/82546/82541 делает сброс MAC записью в I/O-порт (обход ошибки 64-битной записи); без вызова слой пишет в журнал `port I/O (outl 0x0) is not available` и запись теряется - в QEMU это безвредно (карта и так в исходном состоянии), на настоящем железе с этими чипами сброс не случится. Нужно и старым картам (`e100`, `8139too`).
2. `request_firmware`: чтение `/opt/ldhost/lib/firmware/<имя>` (нужны вызовы файлов в `ldhost-rt`); `r8169` без прошивки работает, `iwlwifi` - нет.
3. MSI-X/несколько векторов, `SYS_DMA_ALLOC` с порогом адреса, более одного устройства на процесс.
4. IOMMU (VT-d / AMD-Vi) и его моделирование в QEMU.
5. Блочные устройства, звук; Wi-Fi (`mac80211`/`cfg80211`, мост к `wifi::pc`); видео.
6. Установщик не знает пакета `ldhost` (`crates/installer/src/payload.rs`) - не трогалось по условию задачи.

**Этапы 1-2 (11.12).**

- Этот документ и план; `tools/ldhost` (лицензия, README, каталог `compat`).
- Ядро: `SYS_DEVICE_CONFIG`, `SYS_NETDEV`, интерфейс из процесса (`net/ldhost.rs`), предел DMA 512 КиБ, `devices::reclaim` (драйвер в переписи называет сам хост), настройка «предпочитать слой» (строка OEM в SMBIOS, только для теста), замена мёртвого интерфейса перезапущенным.
- `tools/ldhost` - Rust-хост и **временная замена драйверу Linux**: `e1000.rs` написан на Rust по описанию регистров 8254x; в нём нет кода Linux. Он нужен затем, чтобы доказать слой целиком (захват, конфигурация, BAR, DMA, EEPROM, прерывание, кадры в обе стороны, интерфейс в стеке ядра, перезапуск) до того, как первый настоящий драйвер из Linux потребует `linux-compat`.
- `origin = linux-layer` для `e1000 (linux)`, строка в `devnames::origin`.
- Сценарий `ldhost-e1000`.
- Лицензия рантайма решена: свой рантайм `tools/ldhost/rt` под GPL-2.0-only, хост - отдельное рабочее пространство без крейтов FossAi под GPL-3.0 (раздел 5).

## 6а. Блочные устройства: кардридеры (22.12)

Вариант хоста `storage` (`MODULES.storage`, пакет `ldhost-storage`): MMC-ядро Linux (`drivers/mmc/core`) с SD-драйверами `sdhci-pci` и `rtsx_pci`/`rtsx_pci_sdmmc`. Блочной части Linux (`mmc_block`: blk-mq, gendisk) в хосте нет: карту на шине MMC берёт свой драйвер моста (`compat/src/blk.c`) и читает/пишет секторы через `mmc_wait_for_req()` (CMD17/18/24/25, CMD12, ожидание CMD13 после записи, три попытки).

| Что | Где |
|---|---|
| Вызов | `SYS_NETDEV`, действие `NETDEV_BLOCK_REGISTER` (5): кольцо `LDB1` в памяти `SYS_DMA_ALLOC`, только root и право `devices`, как у сети |
| Кольцо | страница заголовка (носитель: флаги, секторы, поколение, наибольший запрос, имя драйвера, название карты; один запрос: op/lba/count/seq; ответ: done seq/status) + 64 КиБ данных; `BLKRING_*` в `user-abi` и `tools/ldhost/rt/src/abi.rs` |
| Ядро | `crates/kernel/src/block/ldhost.rs` (`HostedDisk` = `disk::BlockDevice`, звонок хоста -> карта вставлена/вынута), монтирование - `usb/storage.rs` (`StorageHandle::Hosted`, `/usb*`, «Извлечь»), короткая задача `cardreader` по требованию |
| Хост | `tools/ldhost/src/block.rs` (цикл: прерывание -> `ldh_poll` -> запрос ядра -> мост), `compat/src/blk.c` (мост, платформенная шина, `mfd_add_devices` для ячеек `rtsx_pci`, scatterlist, `sg_miter`) |

Смерть хоста: кольцо снимается до возврата памяти DMA (`Program::release_devices`), карта размонтируется, `drvd` запускает хост снова. Память в простое: хост живёт, пока есть кардридер (как сетевой); без кардридера `drvd` его не запускает.

## 7. Следующие сетевые драйверы: чего им не хватает (v6.12)

Проверено компиляцией их исходников v6.12 против слоя (11.12, `gcc -fsyntax-only`): общий механизм (модуль, таблица id, probe, net_device, NAPI, sk_buff, DMA, ethtool, PCI) у всех уже работает; не хватает следующего.

| Драйвер | Заголовки (однострочники) | Что дописать в слой |
|---|---|---|
| `e1000e` (82571-82583, ICH8-ICH10, PCH: I217/I218/I219) | `linux/cpu.h`, `timecounter.h`, `pm_qos.h`, `ptp_clock_kernel.h`, `ptp_classify.h`, `suspend.h` | PTP: `struct ptp_clock_info`, `ptp_clock_register` -> `ERR_PTR(-EOPNOTSUPP)` (драйвер живёт без PTP), `timecounter`/`cyclecounter`; `pm_qos` (`cpu_latency_qos_*` - пустые); `ethtool_rxnfc` + константы потоков (`TCP_V4_FLOW`..., `RXH_*`, `ETHTOOL_GRXFH`); `struct ethtool_keee`, `MDIO_EEE_*`; полный список `HWTSTAMP_FILTER_*`; `PCI_LTR_*`; поля `pci_dev` `pme_poll`, `state_saved`; `passthru_features_check`; `dev_pm_set_driver_flags`/`DPM_FLAG_*`. MSI-X драйвер просит и при отказе берёт MSI - уже работает. |
| `igb` (82575/82576/82580, I350, I210/I211) | `linux/i2c.h`, `i2c-algo-bit.h`, `sctp.h`, `bpf.h`, `bpf_trace.h`, `sysfs.h`, `kobject.h`, `lockdep.h`, `hwmon.h`, `net/pkt_cls.h`, `net/xdp.h` | всё из строки `e1000e` (PTP, rxnfc, keee) плюс: `rxfh` (`ethtool_rxfh_param`, `ETH_RSS_HASH_*`), модуль SFP (`ETH_MODULE_SFF_*`), структуры XDP (`xdp_buff`, `xdp_frame`, `netdev_bpf`, `XDP_*` - XDP не включается, нужны для компиляции), tc flower/cbs/etf/taprio (структуры для компиляции), `i2c_algo_bit_data` + `i2c_bit_add_bus` -> ошибка (термодатчик/SFP по I2C - без них), `ifla_vf_info`, `sctphdr`; `CONFIG_IGB_HWMON` не задавать. |
| `r8169` (RTL8169/8168/8101/8125/8126) | `linux/clk.h`, `phy.h`, `net/netdev_queues.h` | **phylib**: `phy_device`, `mii_bus`, `phy_connect_direct`, `phy_start/stop`, `phy_ethtool_*`, `phy_do_ioctl_running`, машина состояний PHY, и PHY-драйвер `drivers/net/phy/realtek.c`. Путь - собрать `drivers/net/phy/{phy.c,phy_device.c,phy-core.c,mdio_bus.c,mdio_device.c,realtek.c,...}` из того же тега отдельными модулями (`MODULES`), а не писать свой; плюс `ethtool_keee`, `MDIO_MMD_AN`/`MDIO_AN_EEE_ADV`, `NETDEV_PCPU_STAT_TSTATS`, `PCIBIOS_SUCCESSFUL`, `ELNRNG`/`EUNATCH`; прошивка (`rtl_fw`) - после `request_firmware`. В QEMU карты нет: проверка только на железе. |

После компиляции компоновка скажет о функциях, которые объявлены, но не написаны (`ptp_clock_register`, `i2c_bit_add_bus` и т. п.) - их тела в `compat/src`. Номера колец для `e1000e`, `igb`, `igc`, `r8169` уже заведены (раздел 6). Порядок шагов - `tools/ldhost/README.md`, «Как добавить драйвер Linux».

## 8. Проводные сетевые драйверы (13.12)

Пакет `ldhost-net-1.0.fpk` (было `ldhost-1.0.fpk`): хост со всеми модулями `MODULES`, `drives` - пары vendor:device проводных модулей, прочитанные из их таблиц `pci_device_id` при сборке (`xtask/src/ldhost_c.rs`, `pci_ids`: символ `__ldh_devtable_pci_<table>`, который даёт `MODULE_DEVICE_TABLE` слоя). Прошивки - пакет `ldhost-net-firmware-<тег linux-firmware>.fpk` (`xtask/src/ldnetfw.rs`), ldhost-net его требует (`requires`).

| Драйвер | Чипы | Собирается | QEMU | Железо | Чего не хватает |
|---|---|---|---|---|---|
| `e1000` | 8254x | да | `ldhost-e1000` | нет | - (сброс через порт теперь работает) |
| `e1000e` | 82571-82583, ICH8-10, I217-I219 | да | `ldhost-e1000e` (82574L) | нет | PTP не регистрируется |
| `igb` | 82575/82576/82580, I350, I210/I211 | да | `ldhost-igb` (82576) | нет | XDP, I2C-датчик, SR-IOV |
| `r8169` + `realtek` (PHY) | RTL8169/8168/8101/8125/8126 | да | нет карты | нет | EEE, LED; phylib свой (`compat/src/phy.c`) |
| `tg3` | Broadcom NetXtreme | да | нет | нет | PHY-драйвер Broadcom для 5785/57780/BCM50610 |
| `bnx2` | NetXtreme II 5706-5716 | да | нет | нет | прошивка bnx2 - в пакете |
| `alx` | Killer/Atheros AR816x/E2200 | да | нет | нет | - |
| `atl1c` | Atheros AR813x/815x | да | нет | нет | - |
| `sky2` | Marvell Yukon 2 | да | нет | нет | - |
| `igc` | I225/I226 | нет (исходники лежат) | нет | нет | AF_XDP (XSK), LED classdev, PTM |
| `ixgbe` | 82598/82599/X540/X550 | нет | нет | нет | не начат |
| USB-Ethernet (`r8152`, `asix`, `ax88179_178a`, `cdc_ether`) | | нет | | | USB-хост в ldhost (передача URB между ядром и процессом) |

Новые вызовы ядра: `SYS_DEVICE_PORT` (107, порты I/O BAR), `SYS_DMA_ALLOC` с порогом адреса, `NETDEV_DRIVER_NAMED` (имя драйвера в заголовке кольца); раздел 2 и `crates/user-abi` - договор. Пункты 1-3 раздела «Не сделано» (порты, `request_firmware`, порог DMA) закрыты; MSI-X и IOMMU остаются.

**Где `drvd` и `pkg` берут пакеты (13.12).** `user_progs::medium`: `/media` установленной системы и носитель Live - `FREEOS/PKG` в `/iso-usb*` (ISO на флешке, Ventoy), `/iso*`, `/usb*`; один пакет в нескольких местах - новее версия. Live с флешки или Ventoy ставит `ldhost-net` (и `ldhost-net-firmware` по `requires`) прямо с носителя (`live-ldhost-usb`, `live-ldhost-ventoy`); носитель, смонтированный после прохода `drvd`, наблюдатель замечает сам. Переключатель `/etc/drivers.cfg` для проводной карты: `drvd linux|native vvvv:dddd`, действует после перезагрузки (`ldhost-drivers-cfg`).

## 8. Wi-Fi через хост: cfg80211/mac80211 и мост к ядру (13.12)

**Решение: вариант (а) — хост для ядра «fullmac»-карта, WPA остаётся нашим.** Сырое «радио» уровня `wifi::radio` (кадры 802.11 туда-обратно) из хоста не получить честно: у карт с прошивкой-offload (iwlwifi/mvm, mt76, rtw89) подтверждения, станция и MAC-контекст живут в прошивке, и без mac80211 их не настроить. Поэтому в хосте работает настоящий стек Linux (`cfg80211` + `mac80211` + драйвер), а граница с ядром — на уровне команд `nl80211`, как у `wpa_supplicant`: скан, подключение (authentication/association делает mac80211), ключи, открыть порт. 4-way handshake WPA2 делает **свой** supplicant ядра (`crates/wifi::supplicant`) по кадрам EAPOL, которые идут обычными Ethernet-кадрами интерфейса. Итог: тот же UI, «Параметры», сохранённые сети и `wifi` в оболочке для родных и linux-layer карт.

- **Исходники** (v6.12, без правок): `linux/net/wireless` (cfg80211, *включая* `nl80211.c`), `linux/net/mac80211`, `linux/drivers/net/wireless/virtual/mac80211_hwsim.[ch]`, `linux/drivers/net/wireless/intel/iwlwifi` (pcie, fw, cfg, mvm; `mei/iwl-mei.h` — только заголовок), `linux/drivers/net/wireless/realtek/rtw88` (PCIe-чипы). **Заголовки подсистем взяты из тега как есть** в `linux/include` (`net/cfg80211.h`, `net/mac80211.h`, `net/regulatory.h`, `net/ieee80211_radiotap.h`, `net/fq*.h`, `net/codel*.h`, `linux/ieee80211.h`, `uapi/linux/nl80211.h`, `uapi/linux/nl80211-vnd-intel.h`): это API самой переносимой подсистемы (тысячи строк структур, которые .c-файлы используют поле в поле), а не ядро; путь поиска — после `compat/include`, так что слой по-прежнему подменяет всё ядро (`xtask/src/ldhost_c.rs`).
- **Новое в слое** (`compat/`): `ldhost/kmore.h` + `src/kmore.c` (Kconfig Wi-Fi-сборки, RCU с отложенными колбэками — `ldh_rcu_run()` в конце оборота главного цикла, rbtree как BST, IDR/IDA, jhash, rhashtable/rhltable, EWMA, tracepoints пустые, debugfs/LED/rfkill/sysfs-заглушки, class/platform device, scatterlist/sg_table, per-CPU, static keys, DMI, cpumask, `request_firmware_nowait` через work, late_initcall), `ldhost/netlink.h` + `src/netlink.c` (одна сетевая ns, notifier'ы netdevice, `register_netdevice` беспроводных интерфейсов, nla_*/nlmsg_*, generic netlink **внутри процесса**: `ldh_genl_call()` выполняет команду семейства, `genlmsg_multicast/unicast` отдают сообщение мосту), `ldhost/crypto.h` + `src/crypto.c` (AES, CCM, GCM, CMAC, CTR, ARC4 — по стандартам; проверены тест-векторами FIPS-197, RFC 4493, RFC 3610, GCM TC2), `ldhost/wnet.h` (EtherType/ARPHRD, drop reasons, очереди sk_buff, `pskb_expand_head`, `alloc_netdev_mqs`), `printk %pV`. `jiffies` стал переменной (`ldh_jiffies_var`, обновляется каждым оборотом/задержкой): в `mac80211.h` есть поле с таким именем. `BUILD_BUG_ON` принимает выражения, которые свёртываются только оптимизатором (iwlwifi).
- **Мост** — `compat/src/wifi.c` (C: команды → запросы nl80211 `TRIGGER_SCAN`, `CONNECT`, `NEW_KEY`/`SET_KEY`, `SET_STATION authorized`, `DISCONNECT`; события nl80211 `NEW_SCAN_RESULTS`/`SCAN_ABORTED`/`CONNECT`/`DISCONNECT` → события кольца, список BSS читается из `rdev->bss_list`), `compat/include/ldhost/whost.h` (шов), `src/wifi.rs` (Rust: кольцо `LDW1`, цикл: прерывание → `ldh_poll` → кадры ядра (сначала!) → команды ядра → статусы hwsim → RCU → звонок). Кольцо и вызов `SYS_NETDEV`/`NETDEV_WIFI_REGISTER = 4` — `rt/src/abi.rs` (`WIFIRING_*`, `WIFI_CMD_*`, `WIFIDEV_DRIVER_*`), сторона ядра — `crates/kernel/src/wifi/ldhost.rs` (`HostedRadio`, fullmac-режим `Station::poll_mlme`), см. `docs/roadmap/2026-12-13.md`.
- **Тестовое радио.** `mac80211_hwsim` (2 радио) в режиме wmediumd: хост регистрируется командой `HWSIM_CMD_REGISTER`, кадры радио 0 (`HWSIM_CMD_FRAME`) уходят в эфир стенда через e1000 **того же хоста** (MAC 02:57:41, строка SMBIOS `fossai.linux-layer=8086:100e`), формат эфира (`0x88b5`, `WAIR`, канал, сигнал, части по 1400 байт) записан заново в `src/wifi.rs`; статус передачи (`HWSIM_CMD_TX_INFO_FRAME`, ACK) — после возврата из вызова (`ldh_wifi_flush`). Точка доступа WPA2 и DHCP — тестовые точки стенда (`xtask/src/harness/wifiap.rs`). Сценарий `ldhost-wifi-hwsim`.
- **Модули** (`linux/MODULES`): `cfg80211 net/wireless -extra-certs.o`, `mac80211 net/mac80211 +rc80211_minstrel_ht.o`, `mac80211_hwsim`, `iwlwifi ... CONFIG_IWLMVM`, `iwlmvm` (объекты `mvm/*.o` от каталога iwlwifi), rtw88 (`rtw88_core`, `rtw88_pci`, чипы 8822b/8822c/8821c/8723d + `*e`). Синтаксис строки: `+file.o` добавить к Makefile, `-file.o` убрать; модуль без `module_init` (библиотека) получает пустой (слабый) вход; `late_initcall` — вторая таблица `ldh_module_late_inits`.
- **Прошивка**: `request_firmware` (файлы, Ethernet-агент 13.12) ищет и в `/opt/wifi-iwlwifi/firmware/` — пакет прошивок Intel, тот же, что у родного iwlwifi (лицензия `LICENCE.iwlwifi_firmware`, отдельный пакет).

**Не сделано / дальше** — см. раздел «Wi-Fi через драйвер-хост Linux: хост» в `docs/roadmap/2026-12-13.md`.
