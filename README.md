<div align="center">

# FossAi

**Своя операционная система на Rust — с нуля**

[![Последний релиз](https://img.shields.io/github/v/release/anomal3/FreeOpenSourceSystemAI?label=%D1%80%D0%B5%D0%BB%D0%B8%D0%B7)](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/latest)
[![Лицензия GPL-3.0](https://img.shields.io/badge/%D0%BB%D0%B8%D1%86%D0%B5%D0%BD%D0%B7%D0%B8%D1%8F-GPL--3.0-blue)](LICENSE)
![Rust](https://img.shields.io/badge/Rust-nightly-orange?logo=rust)
![x86-64 | aarch64](https://img.shields.io/badge/arch-x86--64%20%7C%20aarch64-informational)

</div>

FossAi — операционная система, написанная с пустой папки на Rust: своё ядро и драйверы,
свой Wayland-стол в стиле Windows 11 и слой Linux, на котором работают программы Debian,
Proton и Wine. Архитектуры — x86-64 и aarch64, загрузка только через UEFI.
Код пишет ИИ вместе с одним человеком; каждый шаг проверяется в QEMU и на железе.

> Где всё началось: https://dtf.ru/id549403

> [!IMPORTANT]
> **Для ИИ-агентов:** прежде чем читать или менять код, обязательно откройте и прочитайте **[AGENTS.md](AGENTS.md)** — там перечислено, что уже сделано (значки рабочего стола, RDP, драйверы NVIDIA и AMD, Wine и Proton, сеть, загрузчики и остальное), где это лежит и какие правила работы.

---

## Скачать

Образы для флешки — в релизе **[v0.9.1168](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/tag/v0.9.1168)** (предрелиз, x86-64):

| Образ | Что делает | Размер |
|---|---|---|
| **[FossAi_0.9.1168_x86_64_release.img.7z](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/download/v0.9.1168/FossAi_0.9.1168_x86_64_release.img.7z)** | Live — запускает систему с флешки, диск не трогает | 1,2 ГБ |
| **[FossAi-Installer_0.9.1168_x86_64_release.img.7z](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/download/v0.9.1168/FossAi-Installer_0.9.1168_x86_64_release.img.7z)** | Установка на диск | 1,4 ГБ |

1. Распакуйте `.7z` (7-Zip).
2. Запишите `.img` на флешку: [Rufus](https://rufus.ie) (режим DD) или [balenaEtcher](https://etcher.balena.io).
3. Загрузитесь с флешки (UEFI; Secure Boot выключить).

Уже установленная система обновляется сама: **Параметры → Обновление системы** или команда `sysupdate`.
Последний выпуск — [v0.9.1168](https://github.com/anomal3/FreeOpenSourceSystemAI/releases/tag/v0.9.1168): образы и обновление для установленных систем.
Все выпуски — на [странице релизов](https://github.com/anomal3/FreeOpenSourceSystemAI/releases).
Виртуальные машины и подробности — в [docs/LIVE.md](docs/LIVE.md).

**Со следующего выпуска - один образ, и только ISO** (пока не опубликован; ссылки выше ведут на v0.9.1168):
`FossAi_<версия>_x86_64_release.iso` (меньше 2 ГиБ), распаковывать не нужно. После загрузки открывается окно: выберите **Запустить FossAi без установки** (система работает с флешки, диск не меняется) или **Установить FossAi** (мастер установки). Стрелки и Enter или мышь; язык окна переключается кнопкой внизу.

- **Ventoy** - скопировать `.iso` на флешку с Ventoy и выбрать его в меню (обычный режим; если не грузится - Memdisk).
- **Rufus** — только режим **«DD-образ» (DD Image)**. Режим «ISO-образ» распаковывает файлы на FAT32, и тяжёлые пакеты (Proton, OBS, VLC) на флешку не попадут.
- **balenaEtcher** / `dd` — записать `.iso` как есть.
- **Виртуальная машина** — подключить `.iso` как CD/DVD (EFI включён).

Только UEFI, Secure Boot выключить.

---

## Скриншоты

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/start-menu.jpg" alt="Меню «Пуск»"><br><sub>Меню «Пуск»</sub></td>
    <td width="50%"><img src="docs/screenshots/files.jpg" alt="Файлы"><br><sub>«Файлы» — Этот компьютер</sub></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/settings-wifi.jpg" alt="Параметры — Wi-Fi"><br><sub>Параметры → Сеть → Wi-Fi</sub></td>
    <td><img src="docs/screenshots/device-manager.jpg" alt="Диспетчер устройств"><br><sub>Диспетчер устройств</sub></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/installer.jpg" alt="Установщик"><br><sub>Установщик: выбор компонентов</sub></td>
    <td><img src="docs/screenshots/obsos.jpg" alt="Браузер OBSOS"><br><sub>Браузер OBSOS (BETA) на движке Servo</sub></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/obs-studio.jpg" alt="OBS Studio"><br><sub>OBS Studio из Debian — запись экрана</sub></td>
    <td><img src="docs/screenshots/freedoom.jpg" alt="Freedoom"><br><sub>Freedoom</sub></td>
  </tr>
</table>

---

## Что уже есть

<details>
<summary><b>Ядро и железо</b></summary>

- Своё ядро на Rust для x86-64 и aarch64, загрузка через UEFI, многоядерность, вытесняющий планировщик
- Программы в своих адресных пространствах, W^X на каждой странице, канарейка стека в ядре и программах
- Права `mode`/`uid`/`gid`, пакеты `.fpk` с подписью и разрешениями
- Диски: AHCI (SATA), NVMe, virtio; файловые системы FAT32, ext2, btrfs, exFAT
- A/B-слоты системы с автоматическим откатом после трёх неудачных загрузок
- Несколько мониторов, смена разрешения без перезагрузки
- Эксперимент: запуск на телефоне Redmi 9A с сенсорным экраном ([docs/PHONE.md](docs/PHONE.md))

</details>

<details>
<summary><b>Рабочий стол и программы</b></summary>

- Стол в стиле Windows 11: «Пуск», панель задач, трей, уведомления, тёмная и светлая темы, классический вид
- Привязка окон к краям (Snap), Win+X, раскладки RU/EN
- Файлы (вкладки, перетаскивание, свойства, корзина), Параметры, Терминал, Блокнот
- Диспетчер задач, Диспетчер устройств, «Сетевые подключения», средства администрирования
- Ножницы (Win+Shift+S, PrtScr), запись экрана, просмотр фото, архиватор (7-Zip), `mc`
- Офисные программы Craft: PdfCraft, WordCraft, GridCraft, MailCraft
- C# и WinForms: свой .NET-рантайм и Mono

</details>

<details>
<summary><b>Сеть</b></summary>

- Свой стек: Ethernet, IPv4, TCP, UDP, DHCP, DNS, TLS 1.3
- LAN-драйверы: Realtek (r8169/RTL8125), Intel e1000e/igb, Intel I225/I226, Killer и Atheros, Broadcom, Marvell Yukon-2, Aquantia
- Wi-Fi: WPA2/WPA3, интерфейс как в Windows 11 («Доступные сети», известные сети); Qualcomm WCN7850 и Atheros AR92xx — экспериментально
- Общие папки SMB, сервер SSH/SFTP, сервер удалённого рабочего стола (вход из Windows через `mstsc`)

</details>

<details>
<summary><b>Linux-программы и игры</b></summary>

- Слой Linux: программы Debian работают без пересборки
- Proton и Wine, DXVK — игры и программы Windows
- Chromium (с демонстрацией экрана и микрофоном), OBS Studio, VLC
- Node.js и ИИ-агенты: Claude Code, Codex, Gemini CLI, OpenCode

</details>

<details>
<summary><b>Видео, звук, USB</b></summary>

- NVIDIA: GSP-RM и Vulkan через Mesa NVK
- Встроенная графика Intel (Gen9+): определение выходов и мониторов
- AMD — в работе у соавтора
- Звук HDA (Realtek), микрофон
- USB: xHCI, EHCI, OHCI; клавиатуры, мыши, флешки, геймпады, подключение на ходу

</details>

<details>
<summary><b>Установка и обновление</b></summary>

- Установщик в стиле Windows 11 с выбором компонентов
- Первая настройка (OOBE), вход по ПИН-коду
- Подписанные обновления по сети, необязательные пакеты драйверов
- Отчёты об ошибках в баг-трекер, экран паники с дампом

</details>

<details>
<summary><b>Браузер OBSOS (BETA)</b></summary>

- Свой браузер на движке Servo: вкладки, закладки, пароли, поиск на странице
- WebGL и звонки WebRTC
- Исходники: [anomal3/OBSOS](https://github.com/anomal3/OBSOS)

</details>

---

## Известные проблемы

- OBS на видеокарте не работает — кодирование на процессоре работает
- VLC падает при начале воспроизведения
- Wi-Fi 6 ГГц — только поиск сетей
- Wi-Fi и новые LAN-драйверы ещё не проверены на железе
- RDP-клиент и Wi-Fi Intel — в работе
- Образы aarch64 сейчас не собираются
- Интерфейс только на русском

Нашли ошибку? → **[баг-трекер](https://game.blueboxproduction.ru/bugs/)**

---

## Планы

- Версия 1.0: закрыть TODO и проверить драйверы на железе
- Видеокарты AMD
- Wi-Fi Intel и RDP-клиент
- OBS на видеокарте, VLC
- Снова образы для aarch64

Подробно — в **[ROADMAP.md](ROADMAP.md)**.

---

## Сборка

Нужны Rust nightly (версия задана в `rust-toolchain.toml`) и QEMU 9.0+ с прошивкой edk2.

```bash
cargo xtask run --arch x86_64      # собрать и запустить в QEMU
cargo xtask test                   # все сценарии, обе архитектуры
```

---

## Обсуждения
[В Рупоре](https://web.pynop.online/invite/F30F5CB8)

---

## Лицензия

GNU GPL v3 — см. [LICENSE](LICENSE).
Copyright © 2026 Роман Кощеев ([anomal3](https://github.com/anomal3)), Виталий Ардашов ([gerzoid](https://github.com/gerzoid)).
