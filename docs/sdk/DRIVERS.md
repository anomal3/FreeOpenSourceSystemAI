# Драйверы на C прямо в FossAi: DDK

DDK (Driver Development Kit) — набор, которым драйвер для устройства **этой** машины пишут (или переносят из Linux), собирают, запускают и проверяют прямо в FossAi, а потом присылают разработчикам. Рассчитан на ИИ-агента в терминале (Claude Code, Codex, OpenCode — пакет `nodejs`), но всё то же можно делать руками. Этап 1 — драйверы на C через драйвер-хост Linux (`tools/ldhost`); драйверы на Rust — следующий этап.

## Как это устроено

- Драйвер работает **не в ядре**, а в отдельной программе — драйвер-хосте Linux `ldhost`: слой `linux-compat` даёт драйверу API ядра Linux v6.12, ядро FossAi отдаёт хосту устройство системными вызовами (`docs/LINUX_DRIVER_HOST.md`). Упавший драйвер не роняет систему — `drvd` перезапускает его.
- **Компилятор** — родные clang и ld.lld FossAi (с 21.12; LLVM 23.1 — то же дерево, что у rustc проекта, `ports/llvm`): одна статическая программа `/opt/ddk/llvm/bin/llvm` на своей libc, вызов `llvm clang ...`, `llvm ld.lld ...`, `llvm llvm-ar|llvm-nm|llvm-objcopy ...`; слой Linux и корень Debian не нужны. Rust-часть хоста и слой `linux-compat` приходят **готовыми объектами** этой же сборки FossAi, поэтому `ddk build` компилирует только файлы драйвера и линкует новый бинарь `ldhost-<имя>`.
- **Пакет** `ddk-1.0.fpk` (`/opt/ddk`) — сетевой компонент `ddk`: «Параметры › Приложения › Сетевые компоненты › Набор для драйверов (DDK)» или `ui components add ddk`.

## Подпись: режим разработчика драйверов

Пакет с правом `devices` система ставит, только если он подписан ключом, которому она верит (`/os-keys`): драйвер без IOMMU равен ядру по силе. Ключа выпуска на машине нет, поэтому:

1. `ddk devmode on` делает **ключ этой машины** (`~/.config/ddk/devkey`, 0600) и просит ядро доверять ему.
2. Ядро показывает **окно подтверждения** (как UAC; пароль учётной записи, если он есть). Подтвердить может только человек за экраном: программы не умеют вводить за него. Подтверждение нужно и root.
3. Ядро пишет `/etc/ddk.cfg` (`devmode=1`, `key=<открытый ключ>`).
4. `pkg` верит этому ключу **только** для пакетов `ddk-*` и **только** пока режим включён; на другой машине ключа нет — пакет ставится только здесь. `drvd` запускает пакеты `ddk-*` раньше прочих, при выключенном режиме — никогда. В режиме человек без root читает журнал ядра (`dmesg`) и шлёт `ping` — это нужно `ddk log`/`ddk test`.
5. `ddk devmode off` — тоже через окно подтверждения (с 21.12).
6. То же без терминала: «Параметры › Система › Для разработчиков» — переключатель «Режим разработчика драйверов» запускает тот же `ddk devmode on|off` от имени сеанса; там же состояние DDK с кнопкой «Установить DDK» и список своих драйверов из `~/ddk` (собран ли, запущен ли).

## Команды

| Команда | Что делает |
|---|---|
| `ddk devices` | PCI-устройства машины (как `lspci`), без драйвера — помечены |
| `ddk new <имя> --pci vvvv:dddd --from <каталог> --path drivers/...` | проект `~/ddk/<имя>` из исходников драйвера Linux v6.12 |
| `ddk new <имя> --pci vvvv:dddd --template net\|empty` | проект по шаблону (сетевая карта / любое PCI-устройство) |
| `ddk build` | сборка: файлы драйвера + готовый хост -> `build/ldhost-<имя>`; id карт из таблиц `pci_device_id` |
| `ddk run` | пакет `ddk-<имя>` (подпись ключом машины) -> `drvd` ставит его и запускает для карты, останавливая прежний драйвер |
| `ddk log` | журнал `drvd` и хоста по устройству |
| `ddk test` | probe прошёл, нет упавшего probe; для сети — интерфейс, DHCP, ping, хост жив |
| `ddk stop` | убрать `ddk-<имя>`, карта возвращается прежнему драйверу |
| `ddk submit` | отправить драйвер разработчикам (с согласия — окно подтверждения) |

Проект: `driver.cfg` (имя, `pci=`, `kind=net`, `wifi=`, строки `module=` в синтаксисе `tools/ldhost/linux/MODULES`), `linux/<путь в дереве>/` — исходники Linux без правок, `src/` — свой код по шаблону, `ddk_shim.c`/`ddk_shim.h` — чего не хватает слою (заголовок подключается ко всем файлам драйвера), `include/` — однострочные заголовки, `firmware/` — прошивка (`request_firmware` ищет `/opt/ddk-<имя>/firmware/` первым), `NOTES.md` — заметки. Инструкция агенту — `/opt/ddk/AGENTS.md` (в дереве `tools/ldhost/ddk/AGENTS.md`), скачивание исходников Linux — `node /opt/ddk/share/ddk/fetch-linux.js <каталог> <куда>`.

## Отправка

`ddk submit` работает только после удачного `ddk test` и только если у каждого `.c`/`.h` есть строка `SPDX-License-Identifier` с GPL-2.0 (или MIT/BSD/ISC — их GPL-2.0 принимает): хост — GPL-2.0-only. Сначала печатается и кладётся в `build/submit-preview.txt` всё, что уйдёт: исходники драйвера и шимов, строки модулей, id карт, перепись устройств (только id, классы, драйверы и состояния — без имён и серийных номеров), журналы `ddk test`/`ddk run`, версия FossAi, лицензия каждого файла. Потом — окно согласия. Файл подписывается как `.fbr` (как `bugreport save`) и уходит на трекер (`/bugs/api/driver-submit`, страница «Присланные драйверы» — `https://game.blueboxproduction.ru/bugs/driver-submissions`, при настроенном GitHub — issue `[driver] <имя> (<id>)`). Без сети файл ложится на рабочий стол; его загружают кнопкой «Загрузить файл» на той же странице с любого компьютера.

## У нас: `cargo xtask ddk-import`

```
cargo xtask ddk-import FossAi-driver-e1000-....fbr      # файл
cargo xtask ddk-import 12                                # номер на трекере
cargo xtask ddk-import 12 --dry-run                      # только показать
```

Проверяет метку `.fbr` (ключ отчётов сборки `build/keys/report-hmac.bin`) и лицензию каждого файла; исходники Linux — в `tools/ldhost/linux/<путь>` (файл, который в дереве уже есть и отличается, — отказ: присланное правит код Linux или взято с другого тега), свои файлы и шимы — в `tools/ldhost/contrib/<модуль>/`, строки модулей — в `tools/ldhost/linux/MODULES.contrib` (Wi-Fi — `MODULES.wifi`). `ldhost_c` собирает `contrib/<модуль>/ddk_shim.c` вместе с модулем, `include/` — в пути поиска, `ddk_shim.h` — `-include`; id карт попадают в `drives` пакетов `ldhost-net`/`ldhost-wifi` сами. Дальше — `cargo xtask check`, сценарий QEMU (если у QEMU есть такая карта) или проверка на железе по присланным журналам.

## Сборка DDK

`cargo xtask ddk` — пакет в `build/pkg/ddk-1.0.fpk`; `cargo xtask repo -r --components` кладёт его в каталог компонентов выпуска (`ddk-1.0-x86_64.fzc`). Проверка всей цепочки — сценарий `ddk-e1000`: компонент со стенда, `devmode on`, `new` из исходников e1000, `build`, `run`, `test`, `submit` на трекер стенда, который проверяет файл тем же импортом.

# Драйверы на Rust прямо в FossAi (DDK, этап 2)

Драйвер на Rust — **своя программа** поверх крейта `fossai-driver` (`drivers/fossai-driver`, MIT OR Apache-2.0), без драйвер-хоста Linux и его слоя: `drvd` запускает её для карты (`<программа> vvvv:dddd <место>`), она берёт карту вызовами ядра `SYS_DEVICE_*`, ведёт её из пространства пользователя, а сетевая карта становится интерфейсом системы через кольцо `SYS_NETDEV` (`<имя> (rust)`). Упала — ядро забирает карту, система работает.

## Крейт `fossai-driver`

`no_std` + `alloc`, своя среда (вход с самоперемещением PIE, паника, куча, журнал), документация rustdoc на русском и английском. Цель — стандартная `x86_64-unknown-none` с готовыми `core`/`alloc` (стабильный Rust, без `-Zbuild-std`), компоновка — `fossai-driver.ld` крейта.

| Модуль | Что |
|---|---|
| `pci::Device` | `open`/`from_args`, `config_read8/16/32`/`config_write*`, `find_capability`, `bar_size`, `map_bar` → `Mmio`, `ports` → `Ports`, `dma`/`dma_below` → `Dma`, `wait_irq(ms)` → `Irq::Came(n)`/`Timeout` (MSI или INTx; без прерываний — опрос) |
| `mmio::Mmio` | `read8..64`/`write8..64`, `set32`, `clear32`, `wait32`, `barrier` — volatile, с проверкой границ окна |
| `dma::Dma` | `phys`, `phys_at`, `read*`/`write*`, `read_bytes`/`write_bytes` (с барьерами), `fill` |
| `net` | `NetCard` (`mac`, `link`, `interrupt`, `receive`, `transmit`, `reclaim`, `counters`) и `serve(&dev, &mut card)`; низкий уровень — `NetRing` |
| `log` | `log!("...")` — строка журнала одной записью, `<имя пакета>: ...`; `Mac` для `{}` |
| `time` | `uptime_ms`, `sleep_ms`, `delay_us`, `Deadline`, `wait_until` |
| `sys` | номера вызовов, коды ошибок, раскладка кольца, сырой `syscall`, `read_file` |

Лицензия крейта — MIT OR Apache-2.0: драйвер поверх него может нести любую свободную лицензию, которую берёт дерево FossAi (GPL-2.0, GPL-3.0, MIT, Apache-2.0, BSD…), а сам крейт не линкует крейтов FossAi под GPL-3.0 (номера вызовов выписаны, как в `ldhost-rt`). GPL-3.0 с исключением отвергнуто: это закрыло бы драйверам GPL-2.0-only (перенос из Linux), а разрешительная пара — обычай экосистемы Rust.

## Тулчейн в системе: компонент `ddk-rust`

Сетевой компонент `ddk-rust` (`needs=ddk`, пакет `ddk-rust-1.0.fpk`, `/opt/ddk-rust`): rustc и cargo **1.98.1** (официальный дистрибутив Linux x86-64, SHA-256 закреплены в `xtask/src/ddk_rust.rs`), `rust-lld`, готовые `core`/`alloc`/`compiler_builtins` цели `x86_64-unknown-none` (компонент `rust-std`), `fossai-driver` исходником в источнике-каталоге cargo `/opt/ddk-rust/vendor` (офлайн, без реестров), `share/cargo-config.toml` (цель, флаги, vendor, offline), шаблоны `rust-net` (рабочий драйвер e1000/82540EM) и `rust-empty`, лицензии Rust/LLVM/cargo. Хост-`std` не едет: build.rs и процедурных макросов у драйверов нет. **Временный мост**: rustc и cargo — программы Linux в слое Linux (glibc корня Debian), по правилу проекта их нужно заменить родными (ROADMAP).

## Команды

```
ddk new <имя> --pci vvvv:dddd --lang rust [--template net|empty] [--force]
ddk build <имя>     # bash /opt/ddk-rust/bin/ddk-cargo <проект> build --release (CARGO_HOME и target - в build/ проекта)
ddk run|stop|log|test <имя>
ddk submit <имя> [--server <трекер>]
```

Проект `~/ddk/<имя>`: `driver.cfg` (`lang=rust`, `pci=`, `kind=net|other`), `Cargo.toml` (`fossai-driver = "1.0"`, `license = ...`), `src/`. Пакет `ddk-<имя>` несёт `bin/<имя>`; проверки `ddk test` — карта взята (`<имя>: vvvv:dddd taken`), нет паники, для сети — интерфейс, DHCP, ping, драйвер жив. `ddk submit` — `license` в `Cargo.toml` и SPDX каждого `.rs` со свободной лицензией; JSON несёт `lang=rust`. Инструкция агенту — раздел «Rust» в `/opt/ddk/AGENTS.md`.

## У нас

`cargo xtask ddk-import <файл|номер>` для `lang=rust`: метка, лицензия, раскладка в `drivers/contrib/<имя>/` (член workspace `drivers/`, `[profile]`/`[workspace]` проекта снимаются), сборка на машине сборки тем же Rust уже при проверке. Пакет драйвера — `cargo xtask driver-pkg <имя>` (`build/pkg/<имя>-<версия>.fpk`, `driver=bin/<имя>`, `drives` из `driver.cfg`, подпись ключом выпуска). Нужен rustup `1.98.1` с целью `x86_64-unknown-none`: `rustup toolchain install 1.98.1 && rustup target add x86_64-unknown-none --toolchain 1.98.1`.

`cargo xtask ddk-rust` — пакет (сначала собирает оба шаблона на машине сборки тем же vendor и флагами); `cargo xtask repo -r --components` кладёт `ddk-rust-1.0-x86_64.fzc` в каталог с `needs=ddk`. Проверка цепочки — сценарий `ddk-rust-e1000`.
