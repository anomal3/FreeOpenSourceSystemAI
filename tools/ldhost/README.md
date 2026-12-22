# ldhost - драйвер-хост Linux

Программа, в которой работают драйверы, пришедшие из Linux, - **вне ядра FossAi**, в обычном процессе. Устройство ей отдаёт ядро (`SYS_DEVICE_OPEN`, `SYS_DEVICE_MAP`, `SYS_DMA_ALLOC`, `SYS_DEVICE_WAIT`, `SYS_DEVICE_CONFIG`), сетевой интерфейс она регистрирует через `SYS_NETDEV`. Архитектура, план и список эмулируемых функций - [docs/LINUX_DRIVER_HOST.md](../../docs/LINUX_DRIVER_HOST.md).

## Лицензия этого каталога

**GPL-2.0-only** (текст - `LICENSE`), в отличие от остального репозитория (GPL-3.0). Причина: ядро Linux - `GPL-2.0-only`, а `GPL-2.0-only` и `GPL-3.0` в одной программе несовместимы. Поэтому всё, что соприкасается с кодом Linux (хост, слой `linux-compat`, драйверы), лежит здесь и собирается в отдельный исполняемый файл. С ядром FossAi он говорит только системными вызовами; код друг друга они не линкуют.

- В каждом файле `tools/ldhost` - `SPDX-License-Identifier: GPL-2.0-only`.
- **Исходники драйверов Linux** лежат в `linux/` неизменёнными, только нужные каталоги, с тегом (`linux/VERSION`) и лицензией (`linux/COPYING`, `linux/README.md`) - решение владельца 11.12 (раньше план был «скачивать в `build/`»).
- Сюда нельзя копировать код из остального репозитория (GPL-3.0) и нельзя копировать отсюда в остальной репозиторий. Номера системных вызовов и раскладка кольца - описание интерфейса (факты); они выписаны числами в `rt/src/abi.rs` («ABI ядра FossAi, номера стабильны»), без зависимости от `crates/user-abi`.
- **Ни одного крейта FossAi под GPL-3.0 в зависимостях** (решение владельца 11.12: FossAi остаётся GPL-3.0-only, у хоста свой рантайм). Хост - отдельное рабочее пространство Cargo (`Cargo.toml` здесь, свой `Cargo.lock`), зависит только от `rt/` и сторонних крейтов под MIT/Apache-2.0 (сейчас `linked_list_allocator`). Добавляя зависимость, проверьте её лицензию: GPL-3.0 и «GPL-3.0-or-later»-только крейты сюда нельзя.

## Состав (этап 3, 11.12)

| Файл | Что |
|---|---|
| `rt/` (`ldhost-rt`) | свой рантайм хоста (GPL-2.0-only): вход `ldhost_rt_entry` с самоперемещением PIE (`src/start.rs`, ассемблер x86-64/AArch64) и `entry!`, `Args`; паника и `__stack_chk_fail`; сырые системные вызовы `syscall` и номера/раскладки `abi`; куча (арены `SYS_MMAP` + `linked_list_allocator`); журнал `Line`/`println`/`eprintln`; вызовы драйвера (`device_open`, `device_map`, `device_bar_size`, `dma_alloc`, `device_wait`, `device_config_read/write`, `netdev_register/unregister/doorbell`, `sleep_ms`, `uptime_ms`, `exit`); компоновочный сценарий `ldhost.ld` |
| `src/main.rs` | хост: разбор `vvvv:dddd`, `module_init` всех модулей, выбор драйвера по таблице `pci_device_id`, захват устройства, `probe`, кольцо сети (`Ring`), цикл «ждать прерывание -> `ldh_poll` -> кадры ядра в `ndo_start_xmit`» |
| `src/linux.rs` | шов со слоем: вызовы слоя `ldh_*` и то, что хост даёт слою, `ldh_host_*` (журнал, куча, DMA, конфигурация PCI, BAR, ожидание прерывания, время, кольцо сети); пара - `compat/include/ldhost/host.h` |
| `src/dma.rs` | память DMA для слоя: куски `SYS_DMA_ALLOC` по 128 КиБ, нарезка списком свободных (`linked_list_allocator`), физический адрес по виртуальному и обратно |
| `src/clock.rs` | `udelay`/`ktime`: TSC (x86-64, частота меряется по `SYS_UPTIME` при старте) или `cntvct_el0` (AArch64) |
| `build.rs` | подключает архив C-части (`LDHOST_LINUX_LIB`, собирает `xtask/src/ldhost_c.rs`) целиком (`+whole-archive`) |
| `compat/include/ldhost/*.h` | слой `linux-compat`: `types.h` (типы, атрибуты, `kernel.h`, ошибки, порядок байт, биты, атомики, списки, замки), `mm.h` (kmalloc, страницы, фрагменты), `time.h` (jiffies, задержки, таймеры, workqueue, tasklet, completion, wait_event), `device.h` (struct device, dev_*, PM, devm, модули, прошивка), `pci.h` (PCI, MMIO, DMA API, прерывания), `net.h` (sk_buff, net_device, NAPI, очереди, заголовки IP/TCP/UDP), `ethtool.h` (ethtool, MII), `host.h` (шов с Rust), `linux.h` (всё вместе) |
| `compat/include/{linux,asm,net}/*.h` | однострочные заголовки с именами Linux (`#include <ldhost/linux.h>`): драйвер включает что угодно, а видит весь слой |
| `compat/src/*.c` | реализация: `printk.c` (vsnprintf с `%pM`/`%pI4`/`%*ph`..., printk, dev_/netdev_), `lib.c` (строки, биты, CRC, контрольные суммы, сортировка), `mm.c` (куча, фрагменты DMA, страницы, devres, прошивка), `dma.c` (DMA API, bounce-буферы, dma_pool), `pci.c` (модули, драйверы, сопоставление, probe, конфигурация, BAR, прерывания), `sched.c` (время, таймеры, workqueue, tasklet, completion, цикл `ldh_poll`), `net.c` (net_device, NAPI, очереди, приём в кольцо ядра, передача из него, сторож), `skbuff.c`, `ethtool.c` |
| `linux/` | **неизменённые** исходники драйверов Linux `v6.12` (`VERSION`, `COPYING`, `README.md` с SHA-256); список собираемых модулей - `MODULES` |

Ручного `e1000.rs` (замены этапа 2) больше нет: его работу делает настоящий `e1000` из Linux. Он остался в истории git (коммит `1dd076cf`).

**Модель исполнения.** Один поток. Rust-цикл ждёт прерывание (`SYS_DEVICE_WAIT`; будит и звонок ядра о кадре в кольце), потом зовёт `ldh_poll`: обработчики прерываний, опросы NAPI, наступившие таймеры, работы workqueue, tasklet - по очереди, пока есть что делать; потом отдаёт драйверу кадры ядра (`ndo_start_xmit`) и звонит ядру, если пришли кадры. `msleep` останавливает весь хост (для драйвера Linux это контекст процесса - так и задумано); `wait_event`/`wait_for_completion` крутят цикл сами. Замки (`spinlock`, `mutex`) есть, но ничего не исключают - исключать нечего.

**Память.** `kmalloc` - куча хоста (не DMA). Всё, что может читать или писать устройство, - память DMA хоста (`SYS_DMA_ALLOC`): `dma_alloc_coherent`, фрагменты (`napi_alloc_frag`, головы sk_buff - ячейки по 512/1024/2048/4096 байт), страницы (`alloc_pages`). Поэтому `dma_map_single` над ними - просто физический адрес; над чужой памятью (куча, стек) - bounce-буфер с копией. IOMMU нет: адрес шины = физический. Бюджет DMA программы - 1 МиБ (`MAX_DMA_BYTES`, 11.12): e1000 по умолчанию держит 256 буферов приёма по 2 КиБ.

Собирается вместе с программами, но отдельным запуском cargo (`xtask/src/build.rs`, `build_ldhost`): сначала `xtask/src/ldhost_c.rs` компилирует наш clang'ом (`freeos-cc`: цель программ, `-ffreestanding`, PIE, канарейки) `compat/src/*.c` и исходники модулей из `linux/MODULES` в `target/ldhost/c/<цель>/<профиль>/libldhost_linux.a` (пересобирается только изменённое; изменённый заголовок пересобирает всё) и генерирует таблицу `module_init` (`modules.c`); потом cargo собирает Rust-часть и линкует архив. `cargo xtask check` делает то же под обе архитектуры (C компилируется, Rust проверяется). В образ ложится пакетом `ldhost-1.0.fpk` (`xtask/src/package.rs`, `ldhost_driver`), не в `/bin`. Запускает его `drvd` для устройства без драйвера в ядре; руками: `run /opt/ldhost/bin/ldhost 8086:100e 0000:00:04.0`.

## Как добавить драйвер Linux (e1000e, igb, r8169, ...)

1. **Исходники.** Скачать каталог драйвера **того же тега** (`linux/VERSION`, сейчас `v6.12`) - только его, без `include/` ядра - и положить по тому же пути: `linux/drivers/net/ethernet/intel/e1000e/...`. Не править. Дописать таблицу SHA-256 в `linux/README.md`.
2. **Модуль.** Строка в `linux/MODULES`: `e1000e drivers/net/ethernet/intel/e1000e` (+ `CONFIG_X`, если нужны строки `e1000e-$(CONFIG_X) += ...` Makefile). Исходники xtask берёт из `Makefile` каталога сам.
3. **Сборка: `cargo xtask check -a x86_64`.** Чего не хватает, скажет компилятор:
   - `'linux/foo.h' file not found` - создать однострочный `compat/include/linux/foo.h` (`#include <ldhost/linux.h>`, как соседние);
   - необъявленная функция/тип/константа - дописать в подходящий `compat/include/ldhost/*.h`: константы и структуры - по документированному интерфейсу Linux (номера uapi - факты), тела - свои; простое - `static inline` или макрос в заголовке, остальное - функция в `compat/src/*.c`. Член структуры, которого нет (`netdev->foo`), - добавить в структуру слоя.
   - Компоновка (`cargo xtask build`) скажет о функциях, которые объявлены, но не написаны.
4. **Имя интерфейса в ядре.** Ядро называет интерфейс по номеру драйвера в заголовке кольца: таблица `RING_DRIVERS` в `src/main.rs` и `NETDEV_DRIVER_*` в `rt/src/abi.rs`, `crates/user-abi`, `crates/kernel/src/user/driver.rs`. Уже заведены `e1000` (1), `e1000e` (2), `igb` (3), `igc` (4), `r8169` (5); перепись (`crates/devnames`) любое `<имя> (linux)` относит к `linux-layer`.
5. **Пакет.** Поле `drives` пакета (`xtask/src/package.rs`, `ldhost_driver`) - перечислить `vendor:device`, которые драйвер должен получать от `drvd`.
6. **Сценарий.** Скопировать `ldhost-e1000` (`xtask/src/harness/scenarios.rs`) с картой QEMU этого драйвера (`-device e1000e`, `igb`; для r8169 в QEMU карты нет - только железо) и строкой SMBIOS `fossai.linux-layer=vvvv:dddd`; ждать строк самого драйвера (его `probe`/`pr_info`), чтобы сценарий доказывал, что работает код Linux.

Что ещё понадобится известным драйверам (по их исходникам v6.12) - [docs/LINUX_DRIVER_HOST.md](../../docs/LINUX_DRIVER_HOST.md), раздел 7.

## Проверка

`cargo xtask test -r -a x86_64 -s ldhost-e1000` - QEMU с `-device e1000`; сценарий ждёт строк самого драйвера Linux (`e1000: Intel(R) PRO/1000 Network Driver` из `module_init`, `... eth0: Intel(R) PRO/1000 Network Connection` из `e1000_probe`, `NIC Link is Up` из `e1000_watchdog`). QEMU и `-smbios type=11,value=fossai.linux-layer=8086:100e`. Строка OEM в SMBIOS - настройка «предпочитать слой Linux для этой карты», только для теста (`crates/kernel/src/net/ldhost.rs`): ядро не берёт такую карту своим драйвером `e1000`, и её получает хост. На настоящей машине строки нет, карту ведёт родной драйвер.

## Проводные сетевые драйверы (13.12)

- `compat/include/ldhost/netx.h`, `compat/src/netx.c` - то, что просят e1000e, igb, bnx2, alx, atl1c, sky2, tg3, r8169 сверх e1000 (PTP-заглушки, timecounter, XDP/tc-структуры, ethtool rxnfc/RSS/keee, DMI/VPD/I2C/hwmon «нет»); `pci_ids_net.h` - номера PCI.
- `compat/include/ldhost/phy.h`, `compat/src/phy.c` - **свой phylib**: шина MDIO (`mdiobus_*`), PHY-драйверы Linux (`module_phy_driver`, по id), genphy C22, MMD, страницы, `phy_connect*`, машина состояний (раз в секунду и по `phy_mac_interrupt`), ethtool/ioctl. PHY-драйвер Linux (`drivers/net/phy/realtek.c`) собирается как модуль и должен стоять в `MODULES` **раньше** MAC-драйвера.
- `MODULES`: после каталога - `CONFIG_X`, объекты `file.o` (вместо Makefile), `+file.o`/`-file.o`; модуль из одного файла (`obj-$(CONFIG_X) += tg3.o`) находится сам. `LDHOST_ONLY=drivers/net/ethernet,...` - собрать только эти каталоги.
- Пакет `ldhost-net-1.0.fpk` (`xtask/src/package.rs`, `ldhost_net`): `drives` собирается из таблиц `pci_device_id` модулей (`ldhost_c::pci_ids`), прошивки - `ldhost-net-firmware` (`xtask/src/ldnetfw.rs`). Новый драйвер больше не требует номера кольца: ядро берёт имя из заголовка (`NETDEV_DRIVER_NAMED`).
- Порты (`inb/outl`) - `SYS_DEVICE_PORT`; `request_firmware` - файлы пакетов (`compat/src/mm.c`, `firmware_dirs`); `dma_set_mask` - порог адреса `SYS_DMA_ALLOC`.
- Проверка: `cargo xtask test -r -a x86_64 -s install,ldhost-e1000,ldhost-e1000e,ldhost-igb`.

## Wi-Fi (13.12)

cfg80211, mac80211 (с nl80211, без сокетов: generic netlink внутри процесса), mac80211_hwsim, iwlwifi+iwlmvm, rtw88 (PCIe) и ath9k (Atheros 802.11n PCI/PCIe, с 20.12: ath, ath9k_hw, ath9k_common, ath9k; недостающее - `compat/include/ldhost/wdrv.h`), rtw89 (Realtek 802.11ax/be PCIe, с 20.12: rtw89_core, rtw89_pci, 8851BE/8852AE/8852BE/8852BE-VT/8852CE/8922AE; прошивки - пакет `ldhost-wifi-firmware`), mt76 (MediaTek PCIe, с 20.12: mt76, mt76_connac_lib, mt792x_lib, mt7921e - MT7921/MT7920/MT7922, mt7925e - MT7925; kthread как работа очереди и page_pool - `compat/src/wdrv.c`), ath10k (Qualcomm Atheros 802.11ac PCIe, с 21.12: ath10k_core, ath10k_pci - QCA988x/QCA6174/QCA9377/QCA99x0/QCA9984/QCA9888/QCA9887; kfifo, ACPI/SMBIOS «нет» - `compat/include/ldhost/wdrv.h`), rtlwifi (Realtek 802.11n/ac PCIe, с 21.12: rtlwifi, rtl_pci, btcoexist, RTL8192CE/8192SE/8192DE/8723AE/8723BE/8188EE/8192EE/8821AE; после rtw88 - общий id достаётся rtw88), iwldvm (старые Intel: 100/105/130/135, 1000/1030, 2200/2230, 5100/5150/5300/5350, 6150/6200/6205/6230/6235/6250/6300, с 21.12: `CONFIG_IWLDVM` у `iwlwifi` + модуль `iwldvm`; прошивки - `ldhost-wifi-firmware`), brcmfmac (Broadcom FullMAC PCIe, с 21.12: brcmutil, brcmfmac с msgbuf и встроенными wcc/cyw/bca - BCM4350/4356/43570/4358/4359/43602/4364/4365/4366/4371/43596, Apple 4377/4378/4387; без mac80211 - мост говорит с его `cfg80211_ops` теми же запросами nl80211; `-I` из `ccflags-y` Makefile), brcmsmac (Broadcom 802.11n softmac на шине bcma, с 21.12: `bcma` + `brcmsmac` - BCM4313/43224/43225; устройства и драйверы шины связывает маленькое ядро драйверов `compat/src/kmore.c`; в `drives` - только его карты, слово `ids=` строки `MODULES`) из v6.12 — `linux/MODULES.wifi`, собираются в хост только с `FOSSAI_LDHOST_WIFI=1` (`=hwsim` — только стек и тестовое радио). Мост к ядру — кольцо `LDW1` (`SYS_NETDEV`, действие 4; `rt/src/abi.rs`): хост для ядра — fullmac-карта, WPA2 делает supplicant ядра. После `probe` хост ждёт интерфейс до 30 с (прошивка через `request_firmware_nowait` - работа слоя; 21.12), Wi-Fi-интерфейс fullmac-драйвера из `register_netdev` идёт через netdev-уведомления cfg80211 (`compat/src/net.c`). Код: `compat/src/{kmore,netlink,crypto,wifi}.c`, `compat/include/ldhost/{kmore,netlink,crypto,wnet,whost}.h`, `src/wifi.rs`. Заголовки подсистем Wi-Fi взяты из тега в `linux/include` (после `compat/include` в пути поиска). Строка `MODULES`: `+file.o`/`-file.o` — добавить/убрать объект Makefile; модуль без `module_init` получает пустой вход. Сценарий — `ldhost-wifi-hwsim`. Подробно — `docs/LINUX_DRIVER_HOST.md`, раздел 8.

**Несвободный Broadcom wl** (21.12): отдельный вариант хоста `FOSSAI_LDHOST_WIFI=wl` (стек hwsim + открытая часть wl + загрузчик закрытого объекта Broadcom) - только в сетевом компоненте `broadcom-wl`, не в `ldhost-wifi` и не в ISO; закрытую часть FossAi не распространяет. Почему и как - [`broadcom-wl/README.md`](broadcom-wl/README.md). Слово `cflag=` строки `MODULES` добавляет флаг компилятора файлам модуля.

## Кардридеры (22.12)

Вариант `storage` (`linux/MODULES.storage`, `xtask` - `ldhost_c::with_wifi(Some("storage"))`, флаг `-DLDH_STORAGE=1`): MMC-ядро Linux, `sdhci` + `sdhci-pci`, `rtsx_pci` + `rtsx_pci_sdmmc`; пакет `ldhost-storage-1.0.fpk` (`package::ldhost_storage`, на носителе `LDHOSTST.FPK`).

- `compat/include/ldhost/blk.h`, `compat/src/blk.c` - scatterlist (`sg_alloc_table`, `sg_copy_*`, `sg_miter_*`, `dma_map_sg`), регуляторы/GPIO/OF/ACPI «нет», платформенная шина (по имени и `id_table`) и `mfd_add_devices`, CQHCI «нет»; **мост**: драйвер на шине MMC вместо `mmc_block` (`ldh_blk_*`), читает и пишет секторы `mmc_wait_for_req()`.
- `src/block.rs` - блочное кольцо ядра `LDB1` (`NETDEV_BLOCK_REGISTER`), цикл хоста; `ldhost --claims vvvv:dddd` - какой драйвер хоста возьмёт карту (без карты).
- Шина без `match()`, но с `probe()` (шина MMC) подходит любому драйверу, как в Linux (`kmore.c`); `ldh_pci_claims_class` учитывает класс (sdhci-pci берёт SD-контроллеры по классу `0805`).
- Проверка: `cargo xtask test -r -a x86_64 -s ldhost-block` (QEMU `sdhci-pci` + `sd-card`).

