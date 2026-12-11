# Исходники драйверов Linux

Здесь лежат **неизменённые** файлы ядра Linux, которые собираются в драйвер-хост `ldhost` поверх слоя `../compat`.

- **Версия:** тег `v6.12` (файл `VERSION`) из https://github.com/torvalds/linux (то же, что архив `linux-6.12.tar.xz` на kernel.org). Все драйверы здесь - из одного тега; обновление тега - для всех сразу.
- **Лицензия:** GPL-2.0-only (как у ядра Linux: `COPYING` - файл ядра; полный текст GPL-2.0 - `../LICENSE`). Авторские права - у авторов файлов, указаны в их заголовках (`SPDX-License-Identifier: GPL-2.0`, `Copyright(c) 1999 - 2006 Intel Corporation`).
- **Берётся только нужное:** каталог драйвера целиком, раскладка путей - как в дереве Linux (`drivers/net/ethernet/intel/e1000/...`). Заголовки ядра (`include/linux/...`) **не** копируются: их заменяет свой слой `../compat/include`.
- **Какие модули собираются:** `MODULES` (строка на модуль; список исходников берётся из `Makefile` каталога, как у Kbuild).

| Модуль | Каталог | Файлы | Проверено |
|---|---|---|---|
| `e1000` | `drivers/net/ethernet/intel/e1000` | `Makefile`, `e1000.h`, `e1000_ethtool.c`, `e1000_hw.c`, `e1000_hw.h`, `e1000_main.c`, `e1000_osdep.h`, `e1000_param.c` | QEMU `-device e1000` (82540EM), сценарий `ldhost-e1000` |

SHA-256 файлов `e1000` (v6.12):

```text
789af8834dcf4d8251226a976c665143100da5e48967f5b6e9afd305b4ff1bae  Makefile
b210b51829faf870d4b6563d2f82afb6c6ae33fad95ea7a4858bb404d32fd872  e1000.h
b120b1fcbceede9811cffdb1be4e72867456a8bc3eb3cf067799de6fb68c9ec2  e1000_ethtool.c
ef8b207d22cac4560e71196077a9e1f50f697ad86e4f79bf1e68caf57d96a298  e1000_hw.c
e3c8b99f42b640c98560341017474978ca0c23452dc0754eb63fc67009380ea3  e1000_hw.h
cbf3e1c7443bbb9d51e299bb6d017d08c99dd9ba3aa5c58383deefab7b8d5c60  e1000_main.c
14ee85dc1070095ded89a137c791082f7dc3b30b036c177de179220f3d1b72a7  e1000_osdep.h
25a3debe1be12609f76d347043f6e160376d344f54d72e9b5cf17bbd5d2fec7c  e1000_param.c
```

Править эти файлы нельзя: всё, чего драйверу не хватает, дописывается в `../compat`. Как добавить следующий драйвер - `../README.md`, раздел «Как добавить драйвер Linux».
