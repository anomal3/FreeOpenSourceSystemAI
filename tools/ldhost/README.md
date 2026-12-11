# ldhost - драйвер-хост Linux

Программа, в которой работают драйверы, пришедшие из Linux, - **вне ядра FossAi**, в обычном процессе. Устройство ей отдаёт ядро (`SYS_DEVICE_OPEN`, `SYS_DEVICE_MAP`, `SYS_DMA_ALLOC`, `SYS_DEVICE_WAIT`, `SYS_DEVICE_CONFIG`), сетевой интерфейс она регистрирует через `SYS_NETDEV`. Архитектура, план и список эмулируемых функций - [docs/LINUX_DRIVER_HOST.md](../../docs/LINUX_DRIVER_HOST.md).

## Лицензия этого каталога

**GPL-2.0-only** (текст - `LICENSE`), в отличие от остального репозитория (GPL-3.0). Причина: ядро Linux - `GPL-2.0-only`, а `GPL-2.0-only` и `GPL-3.0` в одной программе несовместимы. Поэтому всё, что соприкасается с кодом Linux (хост, слой `linux-compat`, драйверы), лежит здесь и собирается в отдельный исполняемый файл. С ядром FossAi он говорит только системными вызовами; код друг друга они не линкуют.

- В каждом файле `tools/ldhost` - `SPDX-License-Identifier: GPL-2.0-only`.
- **Исходники драйверов Linux** в репозиторий не кладутся: скачиваются в `build/ldhost/` (см. документ, раздел 4).
- Сюда нельзя копировать код из остального репозитория (GPL-3.0) и нельзя копировать отсюда в остальной репозиторий. Номера системных вызовов и раскладка кольца - описание интерфейса (факты); они выписаны числами в `rt/src/abi.rs` («ABI ядра FossAi, номера стабильны»), без зависимости от `crates/user-abi`.
- **Ни одного крейта FossAi под GPL-3.0 в зависимостях** (решение владельца 11.12: FossAi остаётся GPL-3.0-only, у хоста свой рантайм). Хост - отдельное рабочее пространство Cargo (`Cargo.toml` здесь, свой `Cargo.lock`), зависит только от `rt/` и сторонних крейтов под MIT/Apache-2.0 (сейчас `linked_list_allocator`). Добавляя зависимость, проверьте её лицензию: GPL-3.0 и «GPL-3.0-or-later»-только крейты сюда нельзя.

## Состав (этап 2)

| Файл | Что |
|---|---|
| `rt/` (`ldhost-rt`) | свой рантайм хоста (GPL-2.0-only): вход `ldhost_rt_entry` с самоперемещением PIE (`src/start.rs`, ассемблер x86-64/AArch64) и `entry!`, `Args`; паника и `__stack_chk_fail`; сырые системные вызовы `syscall` и номера/раскладки `abi`; куча (арены `SYS_MMAP` + `linked_list_allocator`); журнал `Line`/`println`/`eprintln`; вызовы драйвера (`device_open`, `device_map`, `dma_alloc`, `device_wait`, `device_config_read/write`, `netdev_register/unregister/doorbell`, `sleep_ms`, `uptime_ms`, `exit`); компоновочный сценарий `ldhost.ld` |
| `src/main.rs` | хост: разбор `vvvv:dddd`, кольцо сети (`Ring`), цикл «ждать прерывание, обслужить карту», журнал |
| `src/e1000.rs` | **временная замена** драйверу Linux: Intel 8254x на Rust по описанию регистров. Кода Linux нет. Заменяется настоящим `e1000` из Linux на этапе 3 |
| `compat/` | будущий слой `linux-compat` (заголовки и функции ядра Linux, этап 3); пока пуст |

Собирается вместе с программами, но отдельным запуском cargo (`xtask/src/build.rs`, `build_ldhost`: `--manifest-path tools/ldhost/Cargo.toml`, каталог `target/ldhost`, свой сценарий `rt/ldhost.ld` и вход `ldhost_rt_entry`, остальные флаги - как у программ); `cargo xtask check` проверяет его под обе архитектуры. В образ ложится пакетом `ldhost-1.0.fpk` (`xtask/src/package.rs`, `ldhost_driver`), не в `/bin`. Запускает его `drvd` для устройства без драйвера в ядре; руками: `run /opt/ldhost/bin/ldhost 8086:100e`.

## Проверка

`cargo xtask test -r -a x86_64 -s ldhost-e1000` - QEMU с `-device e1000` и `-smbios type=11,value=fossai.linux-layer=8086:100e`. Строка OEM в SMBIOS - настройка «предпочитать слой Linux для этой карты», только для теста (`crates/kernel/src/net/ldhost.rs`): ядро не берёт такую карту своим драйвером `e1000`, и её получает хост. На настоящей машине строки нет, карту ведёт родной драйвер.
