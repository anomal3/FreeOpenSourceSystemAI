# AGENTS.md — прочитать перед любой работой

Для ИИ-агентов (Claude Code, Codex, Gemini CLI, OpenCode и других). Здесь перечислено, **что в FossAi уже сделано** и где это лежит. Прежде чем что-то писать, найдите свою тему в списке и откройте указанный код: не делайте второй раз то, что уже есть.

## Правила

1. Прочитать этот файл и короткий [ROADMAP.md](ROADMAP.md) (открытые задачи, известные проблемы). Датированные записи [docs/roadmap/](docs/roadmap/README.md) открывать только по теме своей работы (`git grep -n "слово" -- docs/roadmap`).
2. Изменения проверять в QEMU: `cargo xtask check`, `cargo xtask test -a x86_64 -s <сценарий>` (сценарии — `xtask/src/harness/scenarios.rs`).
3. Всё собирается в `build/`; снимки сценариев — в `photos/tests/`. Ключи из `build/keys` не трогать и не коммитить.
4. AMD (`crates/kernel/src/display/amd*`, `linux/drm/amdgpu.rs`) ведёт соавтор — без договорённости не менять.
5. Запись о работе (что сделано, как проверено, что осталось) — **только** в `docs/roadmap/ГГГГ-ММ-ДД.md` за день работы: файла нет — создайте, допишите раздел `## <заголовок>`; файл больше ~250 КБ — начните `ГГГГ-ММ-ДД-2.md`. В `ROADMAP.md` не дописывать: там правят только «Открытые задачи» и «Известные проблемы» (появилась задача — строка со ссылкой на датированный файл, сделали — удалить строку) и список свежих файлов.
6. Сделали новое — допишите сюда одну строку.

## Что сделано

### Загрузка и установка
- Загрузчик UEFI — `crates/boot-uefi`; загрузка без UEFI (телефон) — `crates/boot-bare`; общие структуры — `crates/boot-info`.
- A/B-слоты с откатом после неудачных загрузок — `crates/slots`, `crates/kernel/src/slot.rs`.
- Установщик в стиле Windows 11 с выбором компонентов — `crates/installer`.
- Экран установщика: все GOP-хэндлы, вывод через GOP Blt, на 4K пиксели вдвое, отчёт `\FREEOS\GOP.TXT` на ESP - `crates/installer/src/screen.rs`, [docs/roadmap/2026-12-06.md](docs/roadmap/2026-12-06.md). Режим не больше панели по EDID (`fit`, `panel_target`) - [08.12](docs/roadmap/2026-12-08.md).
- Live из окна выбора: экран «Подготовка FossAi к запуску» с полосой, тихий загрузчик (`LiveSplash` в load options) - `crates/installer/src/choice.rs`, `crates/boot-uefi/src/splash.rs`, [08.12](docs/roadmap/2026-12-08.md).
- Первая настройка (OOBE), экран блокировки, вход по паролю и ПИН-коду — `crates/kernel/src/ui/{oobe,lock}.rs`, `user/signin.rs`.

### Обновление и пакеты
- ISO 9660: тяжёлые файлы лежат в дереве ISO, не в ESP; потоковый читатель `crates/disk/src/iso9660.rs`, установщик читает с носителя через BlockIo (`installer/src/payload.rs`), ядро Live с USB - `kernel/src/fs/isofs.rs`; план - `docs/ISO_PLAN.md`.
- ISO сжимает сам (этап 3): пакеты `.fpk` лежат в дереве как `NAME.FZC` - контейнер `crates/fzc` (куски по 256 КиБ, deflate, индекс, crc32), писатель `xtask/src/image.rs` (`FOSSAI_ISO_STORE=1` - без сжатия), установщик разжимает на лету (`payload.rs`), ядро показывает `.FZC` как `.FPK` (`fs/isofs.rs`).
- **Единый ISO** (07.12): при загрузке окно «Запустить FossAi без установки» / «Установить FossAi»; живой загрузчик лежит на ESP как `EFI/FOSSAI/LIVE.EFI` и читает ядро и initrd из дерева ISO - `crates/installer/src/choice.rs`, `crates/boot-uefi/src/{isovol,volume}.rs`, `xtask/src/{image,release}.rs` (`Kind::Release`), сценарии `iso-choice*`, [docs/roadmap/2026-12-06.md](docs/roadmap/2026-12-06.md).
- **Ventoy / ISO-файл на флешке** (11.12): Live ищет `*.iso` в корне и каталогах первого уровня тома флешки (exFAT/FAT32), открывает файл как ISO (loop `FileDisk` в `fs/isofs.rs` `IsoFs::mount_file`), берёт FossAi своей сборки и монтирует в `/iso-usb*` - `usb/storage.rs` `mount_iso_file`; прошивка iwlwifi и из `/iso-usb*`; образ флешки Ventoy со своим форматировщиком exFAT - `xtask/src/harness/stick.rs` `build_ventoy`, сценарий `iso-ventoy`, [11.12](docs/roadmap/2026-12-11.md).
- Подписанные обновления по сети, установка при перезагрузке с процентами — `crates/osupdate`, `crates/user-progs/src/bin/sysupdate.rs`, `xtask/src/repo.rs`, `tools/update-server`.
- Пакеты `.fpk` с подписью и разрешениями — `crates/fpk`, `bin/pkg.rs`.
- Необязательные пакеты драйверов и служба `drvd` (горячее подключение) — `bin/drvd.rs`, `bin/devmgr.rs`.
- **Пакеты с носителя Live** (13.12): общий поиск пакетов для `drvd` и `pkg` - `/media`, `/iso-usb*`, `/iso*`, `/usb*` + `FREEOS/PKG`, без дублей, новее версия - `crates/user-progs/src/medium.rs`; Live ставит ldhost-net с флешки/Ventoy, `drvd linux|native` для проводной карты; сценарии `live-ldhost-usb`, `live-ldhost-ventoy`, `ldhost-drivers-cfg`, [13.12](docs/roadmap/2026-12-13.md).
- Восстановление после неудачного обновления: проверка здоровья перед подтверждением слота, сторож, режим восстановления, отзыв выпуска (`revoked=`), отменённая версия не ставится повторно, инъекция отказов (`fault`), сценарии `update-reject|power-cut|panic|nodesktop` — `crates/slots`, `kernel/src/slot.rs`, `boot-uefi/src/slot.rs`, [09.12](docs/roadmap/2026-12-09.md).
- Шаблон проекта C# для Visual Studio/Rider (`dotnet new fossai-winforms`), сборка сразу даёт `.fpk` — `tools/fossai-templates` (установка `install.cmd`).
- SDK для сторонних программ: `crates/fossai-sdk`, `tools/cargo-fossai` (`cargo fossai new|build|pack|run`, шаблоны Rust и C#: `--lang cs [--runtime clr|mono]`), пример `examples/hello`, документация `docs/sdk/`.
- **FossAi.Sdk для C#** (пакет NuGet, пространства имён `FossAi.*`; уведомления, сведения об ОС, пакет, сырой вызов): `tools/fossai-sdk-dotnet/FossAi.Sdk`, связь с ядром - `InternalCall` `FossAi.Internal.Interop` в `crates/clr-vm/src/natives.rs`, вызовы ядра `SYS_NOTIFY`/`SYS_SYSTEXT` (`crates/user-abi`), шаблон `tools/fossai-templates`, сценарий `sdk-dotnet`, [docs/sdk/DOTNET.md](docs/sdk/DOTNET.md).
- **Установка с сайта `curl … | bash`** (10.12): конвейер и `VAR=1 cmd` в оболочке ищут программы по имени у каждого звена, `|` в кавычках не режет, `/etc/<файл>` для родных программ падает на эталон образа, PATH программ Linux содержит `~/.local/bin` и `/opt/<пакет>/bin`, в пакете nodejs есть curl/sed/find/unzip/tar - `crates/kernel/src/shell.rs`, `user/{syscall,mod}.rs`, `xtask/src/nodejs.rs`, сценарий `bluegent`, [docs/roadmap/2026-12-10.md](docs/roadmap/2026-12-10.md).
- **Установщик SDK для C# и двуязычная документация** (`FossAi-SDK-<версия>-setup.exe` Inno Setup и zip с `install.ps1`; подсказки IntelliSense en/ru: `doc/ru/FossAi.Sdk.xml`, проверка `Check-DocXml.ps1`; справочник API из XML): `tools/fossai-sdk-installer` (`build-release.ps1` -> `build\sdk-release`), документация `docs/sdk/en`, `docs/sdk/ru`, [docs/roadmap/2026-12-10.md](docs/roadmap/2026-12-10.md).

### Ядро и диски
- Свое ядро x86-64 и aarch64, SMP, вытесняющий планировщик — `crates/kernel/src/{arch,sched,mm,irq}`.
- ACPI/AML — `crates/aml`; PCI — `kernel/src/pci.rs`.
- AHCI, NVMe, virtio; FAT32, ext2, btrfs, exFAT — `kernel/src/{block,fs}`, `crates/{ext2,btrfs}`.
- Права `uid`/`gid`/`mode`; подтверждение действий администратора (UAC, пока только сеть) — `kernel/src/ui/uac.rs`.
- Фаззинг разборщиков внешних данных (19 целей) — `crates/fuzz`, запуск `tools/fuzz/README.md`.
- Зависшее окно не вешает стол: «(Не отвечает)», «Завершить / Подождать», кадр стола не ждёт занятый том (`fs::any_busy`) — `ui/{mod,window}.rs`, сценарии `hang-window`, `files-cancel`.
- Экран паники с дампом, отчёты об ошибках — `panicdump.rs`, `bin/bugreport.rs`, `tools/bugtracker`. Отчёт без сети: подписанный файл `.fbr` на рабочий стол (`bugreport save`) и загрузка на странице трекера (`/api/upload`) — [docs/roadmap/2026-12-06.md](docs/roadmap/2026-12-06.md).
- **Нет драйвера и происхождение драйвера** (11.12): имена устройств и таблица происхождения (`native` / `linux-port` / `linux-layer`; новому драйверу — строка в `ORIGINS`) — `crates/devnames`; поля переписи `SYS_DEVICES` и шина `input` (PS/2, I2C-HID из ACPI) — `kernel/src/devices.rs`, `input/probe.rs`; отчёт — `bin/bugreport.rs`; диспетчер устройств — `bin/devmgr.rs`; раздел «Нет драйвера», `/bugs/drivers` — `tools/bugtracker/server.py`, [docs/roadmap/2026-12-11.md](docs/roadmap/2026-12-11.md).

### Рабочий стол
- Свой композитор, окна, Snap, «Пуск», панель задач, трей, уведомления, темы — `kernel/src/ui`.
- **Значки рабочего стола** (в том числе системные) — `ui/deskicons.rs`, `bin/deskicon.rs`; «Открыть с помощью», корзина, перетаскивание — `ui/{openwith,trash,dragdrop}.rs`.
- Обои, заставка, звуки, «Ножницы», запись экрана — `ui/{wallpaper,saver,sounds,snip,capture}.rs`, `crates/screencast`.
- «Параметры» — `ui/settings`.
- Программы: «Файлы», Блокнот, фото, архиватор (7-Zip), `mc`, Диспетчер задач, Диспетчер устройств, «Сетевые подключения», средства администрирования — `crates/user-progs/src/bin`.
- Офисные программы Craft — `ports/craft`.
- Мобильный режим и телефон — [docs/PHONE.md](docs/PHONE.md).

### Сеть
- Свой стек (Ethernet, IPv4, TCP, UDP, DHCP, DNS) — `kernel/src/net`, `bin/dhcp.rs`; TLS 1.3 и HTTP — `crates/{tls,x509,http}`.
- LAN: Realtek (`crates/rtl-nic`), Intel e1000e/igb/igc (`crates/intel-nic`), Killer/Atheros (`crates/atheros-nic`), Broadcom (`crates/bcm-nic`), Marvell (`crates/yukon-nic`), Aquantia (`crates/aq-nic`).
- Wi-Fi: общий слой и WPA2/WPA3 (`crates/{wifi,wpa}`), Atheros AR92xx (`crates/ath9k-hw`), Qualcomm WCN7850 (`crates/ath12k`) — на железе не проверены; Intel Wi-Fi — `crates/iwlwifi` и `kernel/src/net/iwlwifi` (11.12, см. ниже).
- **RDP-сервер** (вход из Windows через `mstsc`) — `crates/rdp`, `bin/rdpd.rs`. **Сеанс размера клиента** (11.12): стол переезжает на виртуальные мониторы размера `mstsc` (`CAP_REMOTE_SCREEN`, `Backend::Remote`, `ui/compositor/remote.rs`), физические показывают «Удалённый сеанс»; растягивание окна — Display Control по `drdynvc` (`crates/rdp/src/dynvc.rs`) и deactivation-reactivation (`Server::resize`); `follow=0` в `/etc/rdp.cfg` — «тень» монитора; сценарий `rdp-size`, [11.12](docs/roadmap/2026-12-11.md).
- **Графический конвейер RDP** (12.12): MS-RDPEGFX (`crates/rdp/src/gfx.rs`: caps, Reset Graphics, поверхность, кадры, Frame Acknowledge, сегменты RDP8, DVC Data First/Data), кодек RemoteFX и RemoteFX Progressive на Rust (`crates/rdp/src/rfx.rs`; `mstsc` RDP 10 берёт только Progressive), дочистка тайлов planar/полным качеством (`Server::send_refine`), урон стола вместо сравнения кадров (`CAP_REMOTE_DAMAGE`, `ui/capture.rs` `Damage`), `codec=progressive|rfx|planar|bitmap` и строки `rdpd: stats` в `bin/rdpd.rs`; замеры — `/bin/anim` и сценарий `rdp-perf`, [12.12](docs/roadmap/2026-12-12.md).
- **RDP-клиент** «Подключение к удалённому рабочему столу» (`/bin/mstsc`, TLS 1.3/1.2, NLA CredSSP/NTLMv2 со SPNEGO, буфер обмена, звук, `.rdp`, значок в «Пуск») — `crates/rdp-client`, `crates/user-progs/src/bin/mstsc/`; из ветки `rdpc` в main 11.12, сценарии `rdpc-self`, `rdpc-xrdp`.
- **RDP-клиент: графический конвейер** (13.12): `mstsc` объявляет MS-RDPEGFX (`drdynvc` → `Microsoft::Windows::RDS::Graphics`, caps 8.0…10.7 без H.264, small cache) и декодирует RemoteFX Progressive (в т.ч. first/upgrade, reduce-extrapolate DWT), RemoteFX (RLGR1/RLGR3), ClearCodec (residual, bands, vbar/glyph cache, NSCodec, RLEX), planar, Solid Fill, Surface To Surface, Surface/Cache To Surface, сжатие ZGFX; Frame Acknowledge с queueDepth — `crates/rdp-client/src/{gfx,dvc,zgfx,rfx,progressive,clear}.rs`; вывод без копий (поверхность сервера = кадр клиента, только изменённые прямоугольники), `mstsc: stats …`, `/gfx:0` — по-старому; список разрешений как у mstsc и полоса подключения во весь экран (булавка, качество связи, «Свернуть» — `WIN_STYLE_MINIMIZE`) — `bin/mstsc/{session,dialog}.rs`; сценарии `rdpc-self` (Mirror), `rdpc-bar`, `rdpc-perf`, [13.12](docs/roadmap/2026-12-13.md).
- **Intel e1000e на I219 порядком Linux** (11.12): сброс MAC+PHY и настройка PHY из NVM (чтение NVM SPT+ через флеш BAR0+0xE000 - `crates/intel-nic/src/nvm.rs`), flush колец, исправления при подъёме линка; диагностика - команда оболочки `nic` / `nic reset [mac]`, строки `e1000e      : …` в журнале, счётчики карты через 5/15/60/300 с - `kernel/src/net/intel_gbe.rs`, [docs/roadmap/2026-12-11.md](docs/roadmap/2026-12-11.md).
- **Блокировка компьютера во время RDP-сеанса** (12.12, `lock=1` в `/etc/rdp.cfg`, переключатель «Параметров»): физический монитор — экран блокировки «Компьютер используется удалённо: …», свои клавиатура/мышь помечаются (`input::set_console_held`, `Modifiers::CONSOLE`, `PointerEvent::console`) и идут только туда; вход там рвёт сеанс (`CAP_REMOTE_TAKEN`, error info 5), после отключения компьютер заблокирован - `ui/compositor/remote.rs` (`Console`), `ui/settings/remote.rs`, `bin/rdpd.rs`, сценарии `rdp-lock`, `rdp-lock-off`, [12.12](docs/roadmap/2026-12-12.md).
- SMB — `crates/smb`; SSH/SFTP — `crates/ssh`, `bin/{sshd,sftp-server}.rs`.
- **Настройка IPv4 как в Windows** (11.12): поле адреса из четырёх ячеек 0–255 (автопереход, Backspace назад, вставка, >255 -> 255 с предупреждением) - `crates/mini-ui/src/ipfield.rs`, общее для «Параметры -> Сеть» (`ui/settings/{mod,pages}.rs`: «Параметры IPv4» - IP/DNS автоматически или вручную, «Применить» через `netcfg`, «Состояние», «Диагностика») и `bin/ncpa.rs`; причина «нет сети» словами и счётчики DHCP - `net::adapter::{diagnose,snapshot}` (`netcfg`: `reason`, `dhcp_sent/replies`), сценарий `settings-ipv4`, [docs/roadmap/2026-12-11.md](docs/roadmap/2026-12-11.md).
- **Intel Wi-Fi** (11.12; на железе не проверено): gen2 (AX200/AX201/AX210/AX211) и gen1 — Wireless-AC 9560 на CNVi Cannon Lake (`8086:a370`, ThinkPad P52) и 9260; код по Linux iwlwifi (`origin` = `linux-port`). Транспорт gen1 (загрузка прошивки через FH, планировщик SCD, RFH) — `net/iwlwifi/trans1.rs`, порядок команд (INIT-образ, PHY DB, paging, скан, подключение) — `mvm1.rs`, форматы — `crates/iwlwifi/src/gen1.rs`; прошивка живой системы читается с флешки (`\FREEOS\PKG\IWLWIFI.FPK`); радио отдаётся общему слою `wifi::pc`; сценарий `iwlwifi-nodevice` — [docs/roadmap/2026-12-11.md](docs/roadmap/2026-12-11.md).
- **Кабель на ходу** (13.12): без линка e1000/e1000e/igb кадр не берут (`CardError::NoLink`, `net::card::no_link`), e1000e при потере линка с кадрами в кольце поднимается заново; `net::link_watch` для всех проводных карт: кабель выдернут - адрес по DHCP снят, вставлен - DHCP сразу; virtio-net сообщает линк (VIRTIO_NET_F_STATUS); сценарии `lan-cable`, `lan-cable-e1000`, `lan-cable-virtio`, [13.12](docs/roadmap/2026-12-13.md).
- **IP правят в «Сетевых подключениях»** (13.12): в «Параметрах › Сеть» только «Назначение IP › Изменить» (-> `/bin/ncpa --ipv4`), «Состояние», «Диагностика», «Дополнительные параметры сетевого адаптера» - `ui/settings/pages.rs`; сценарий `settings-ipv4`, [13.12](docs/roadmap/2026-12-13.md).
- **Wi-Fi-карта, которая не запустилась** (13.12): стадия и причина от драйвера (`wifi::pc::{note_card, pending_card, retry_card, note_line}`, iwlwifi) - в трее, «Параметрах › Wi-Fi» («Повторить»), «Свойствах оборудования»; оболочка `wifi` / `wifi log` / `wifi retry`, карта стенда `wifi bench-card`; сценарий `wifi-pending`, [13.12](docs/roadmap/2026-12-13.md).

### Видео, звук, USB
- **NVIDIA:** GSP-RM, вывод на мониторы, Vulkan через Mesa NVK — `display/nvidia*.rs`, `crates/nvgpu`, `linux/drm/nouveau.rs`, [docs/NVK.md](docs/NVK.md).
- **AMD:** в работе у соавтора — `display/amd*`, `linux/drm/amdgpu.rs`, [docs/AMD_PLAN.md](docs/AMD_PLAN.md), [docs/AMD_DRM_PLAN.md](docs/AMD_DRM_PLAN.md).
- **Intel:** выходы и мониторы встроенной графики — `display/intel*.rs`, `crates/intel-disp`.
- Несколько мониторов, EDID — `kernel/src/display`, `crates/edid`.
- Звук HDA и микрофон — `kernel/src/sound`, `crates/hda-quirks`.
- USB xHCI/EHCI/OHCI: клавиатуры, мыши, флешки, геймпады — `kernel/src/usb`, `crates/usb-hid`.
- **Полоса прокрутки и тачпад** (11.12): полоса «Параметров» - общая `mini_ui::kit::ScrollBar` (бегунок, дорожка, наведение); PS/2 Synaptics в абсолютном режиме с прокруткой двумя пальцами и касанием, колесо IntelliMouse - `crates/touchpad`, `kernel/src/arch/x86_64/i8042.rs`, «Параметры -> Клавиатура -> Тачпад», сценарий `settings-scrollbar`, [docs/roadmap/2026-12-11.md](docs/roadmap/2026-12-11.md).

### Программы Linux, Windows и .NET
- Слой Linux (системные вызовы, DRM, программы Debian без пересборки) — `kernel/src/linux`, `xtask/src/debian.rs`.
- **Драйвер-хост Linux** (11.12, этапы 1-3; драйверы Linux - в процессе, не в ядре; лицензия каталога GPL-2.0-only): план `docs/LINUX_DRIVER_HOST.md`, хост `tools/ldhost` (настоящий `e1000` из Linux v6.12 без правок - `tools/ldhost/linux`, список модулей `MODULES`; слой `linux-compat` - `tools/ldhost/compat` (заголовки `include/ldhost/*.h`, однострочные `linux/*.h`, реализация `src/*.c`), сборка C - `xtask/src/ldhost_c.rs`; **как добавить драйвер Linux - `tools/ldhost/README.md`**; отдельное рабочее пространство, свой рантайм GPL-2.0 `tools/ldhost/rt` без крейтов FossAi под GPL-3.0, сборка `xtask::build::build_ldhost`), вызовы `SYS_DEVICE_CONFIG`/`SYS_NETDEV` и кольцо сети (`user/driver.rs`, `net/ldhost.rs`, `NETRING_*` в `user-abi`), пакет `ldhost` (`xtask/src/package.rs`), `origin = linux-layer` (`devnames::origin`), сценарий `ldhost-e1000`, [docs/roadmap/2026-12-11.md](docs/roadmap/2026-12-11.md).
- **Проводные драйверы Linux в ldhost** (13.12): пакет `ldhost-net` (хост + e1000, e1000e, igb, bnx2, alx, atl1c, sky2, tg3, r8169 + PHY realtek; `drives` из таблиц `pci_device_id` при сборке - `xtask/src/ldhost_c.rs` `pci_ids`) и `ldhost-net-firmware` (rtl_nic, tigon, bnx2 - `xtask/src/ldnetfw.rs`); свой phylib `compat/src/phy.c`, `compat/include/ldhost/{netx,phy,pci_ids_net}.h`; вызов `SYS_DEVICE_PORT` (порты I/O BAR), порог DMA в `SYS_DMA_ALLOC`, `request_firmware` из пакетов, `NETDEV_DRIVER_NAMED` (имя драйвера в кольце), кольцо на каждое место (`net/ldhost.rs`); сценарии `ldhost-e1000e`, `ldhost-igb`; [docs/roadmap/2026-12-13.md](docs/roadmap/2026-12-13.md), `docs/LINUX_DRIVER_HOST.md` раздел 8.
- **Wi-Fi через драйвер-хост Linux** (13.12, сторона ядра): fullmac-кольцо `LDW1` (`SYS_NETDEV` `NETDEV_WIFI_REGISTER`, `WIFIRING_*`, `WIFI_CMD_*`/`WIFI_EVT_*` в `user-abi`), адаптер `crates/kernel/src/wifi/ldhost.rs`, режим MLME-offload станции (`Radio::mlme*`, `Station::poll_mlme`, тесты fullmac в `crates/wifi/src/tests.rs`); выбор «встроенный / драйвер Linux» - `/etc/drivers.cfg` (`devnames::choice`, `net::ldhost::linux_chosen`), кнопка в `bin/devmgr.rs`, просьба `linux-`/`native-` в `bin/drvd.rs`, [13.12](docs/roadmap/2026-12-13.md).
- **Wi-Fi через драйвер-хост Linux** (13.12, хост): cfg80211/mac80211/mac80211_hwsim, iwlwifi+iwlmvm, rtw88 из Linux v6.12 в `ldhost` (`tools/ldhost/linux/MODULES.wifi`, сборка с `FOSSAI_LDHOST_WIFI=1|hwsim`), generic netlink в процессе, своя крипто (AES/CCM/GCM/CMAC) — `tools/ldhost/compat/src/{kmore,netlink,crypto,wifi}.c`; мост fullmac-кольцом `LDW1` — `tools/ldhost/src/wifi.rs`; сценарий `ldhost-wifi-hwsim`; `docs/LINUX_DRIVER_HOST.md` раздел 8, [13.12](docs/roadmap/2026-12-13.md).
- **Wine и Proton**, DXVK — `xtask/src/{wine,proton}.rs`, `xtask/src/mesa.rs`.
- Chromium (демонстрация экрана, микрофон), OBS Studio, VLC, Node.js, Java — `xtask/src/{chromium,obs,vlc,nodejs,java}.rs`.
- Свой .NET-рантайм и Mono, C# и WinForms — `crates/{clr-meta,clr-vm}`, `ports/mono`, `tools/dotnet`.
- Браузер OBSOS на Servo — `ports/servo`, отдельный репозиторий [anomal3/OBSOS](https://github.com/anomal3/OBSOS).
- Своя libc и порты (7-Zip, SDL2, NetSurf, mbedTLS, Rust std) — `libc`, `ports`, `crates/freeos-cc`.
- **Сайт fossai-os.github.io** (MkDocs Material, ru/en; SDK-документация и снимки копирует `sync.py`; workflow Pages) - `site/`, `site/README.md`, [docs/roadmap/2026-12-10.md](docs/roadmap/2026-12-10.md).

## Известные проблемы

OBS на видеокарте не работает; VLC падает при воспроизведении; к Wi-Fi 6 ГГц подключиться нельзя; образы aarch64 сейчас не собираются; интерфейс только на русском. Подробности — в [ROADMAP.md](ROADMAP.md).
