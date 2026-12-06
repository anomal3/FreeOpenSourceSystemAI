# FossAi без установки — живая система

Живая система загружается с образа и **ничего не пишет на диски машины**: всё,
что вы делаете, живёт в памяти и исчезает при выключении. Удобно, чтобы
посмотреть систему, не трогая свой компьютер.

Файлы релиза (`x86_64`, только **UEFI** — BIOS не поддерживается). С выпуска,
следующего за v0.9.1168, образы выходят **только в виде ISO** (гибридный: его
можно и подключить как диск ВМ, и записать на флешку «как есть»):

| Файл | Для чего |
|---|---|
| `FossAi_<версия>_x86_64_release.iso` | живая система: флешка, VirtualBox, Hyper-V, QEMU |
| `FossAi-Installer_<версия>_x86_64_release.iso` | установка на диск: флешка или привод ВМ |

Сырой `.img` (выпуски до v0.9.1168 включительно) пишется на флешку так же, как
ISO в режиме DD — способы ниже подходят и ему.

Сколько памяти занимает система в простое: около **44 МиБ** в живом режиме
(окно «О системе» и «Параметры → Главная» показывают это сами).

---

## VirtualBox

1. **Создать** → тип *Other*, версия *Other/Unknown (64-bit)*. Диск не нужен
   (*Do not add a virtual hard disk*).
2. **Настроить** машину:
   - *Система → Материнская плата*: **Включить EFI** — обязательно.
   - *Система → Процессор*: 2–4 процессора.
   - *Память*: от 2 ГБ.
   - *Дисплей → Графический контроллер*: **VBoxVGA**.
   - *Сеть → Адаптер 1 → Дополнительно → Тип адаптера*:
     **Intel PRO/1000 MT Desktop (82540EM)** — адаптер по умолчанию
     (PCnet) системе не знаком, без этой смены сети не будет.
   - *USB*: **USB 3.0 (xHCI)** — через него работает мышь.
3. *Носители* → привод CD/DVD → выбрать `FossAi_<версия>_x86_64_release.iso`.
4. **Запустить.** Через 20–40 секунд — рабочий стол.

Hyper-V: машина *Поколения 2*, безопасную загрузку (Secure Boot) выключить.

QEMU: `qemu-system-x86_64 -machine q35 -m 2G -smp 4 -cpu max
-bios OVMF.fd -cdrom FossAi_<версия>_x86_64_release.iso`.

---

## Флешка (настоящий компьютер)

Нужна флешка от 4 ГБ (каждый ISO — меньше 2 ГБ).
**Всё, что на ней было, будет стёрто** (кроме Ventoy — там файл просто копируется).

Тяжёлые пакеты (Proton, OBS, VLC…) лежат в ISO в сжатом виде вне маленького
загрузочного раздела. Поэтому важно, **как** записан образ:

- **Ventoy** (рекомендуется): один раз поставить Ventoy на флешку, потом просто
  скопировать `.iso` в корень флешки, выбрать его в меню Ventoy.
- **Rufus** ([rufus.ie](https://rufus.ie)): выбрать ISO, в диалоге записи выбрать
  **«Запись в режиме DD-образа» (DD Image)**. **Не** выбирайте «Режим ISO-образа»:
  он распаковывает ISO на FAT32, и тяжёлые пакеты (весь `\FREEOS\PKG`) не
  попадут на флешку — Installer не найдёт, что ставить.
- **balenaEtcher** или **USBImager** (Windows / macOS / Linux): выбрать `.iso`,
  выбрать флешку, «Flash».
- **Linux** (вместо `/dev/sdX` — ваша флешка, проверьте `lsblk`!):

  ```bash
  sudo dd if=FossAi_<версия>_x86_64_release.iso of=/dev/sdX bs=4M status=progress conv=fsync
  ```

**Виртуальные машины:** подключить ISO как CD/DVD (VirtualBox, Hyper-V, QEMU
`-cdrom`) с включённым EFI. Installer с CD ставит систему как с флешки.
Живая система с компакт-диска пока запускается **без пакетов** (Proton, OBS…):
ядро ещё не читает их с привода — только с флешки/диска, см. ROADMAP.

Secure Boot — выключить, только UEFI.

Загрузка: вставить флешку, при включении открыть меню загрузки
(обычно **F12**, **F11**, **F8** или **Esc** — зависит от производителя) и
выбрать флешку с пометкой **UEFI**. Если флешки в меню нет — в настройках
UEFI выключить **Secure Boot**.

---

## Что посмотреть

- **Пуск** (кнопка слева внизу, **Win** или **F1**) — все программы.
- **Файлы**, **Терминал**, **Параметры**, **Диспетчер задач**.
- **О системе** — версия, память, сочетания клавиш.
- В терминале: `help` — список команд.

Браузер **OBSOS** едет на флешке (`\FREEOS\PKG\OBSOS.FPK`) и ставится сам
через полминуты-минуту после загрузки: у живой системы `/opt`, `/var` и
`/root` — тома в памяти (до перезагрузки), туда `pkg` его и раскладывает.
Появится уведомление «OBSOS — Браузер установлен», значок — в меню «Пуск».
Нужно около 1 ГБ свободной памяти. Остальные пакеты (llama.cpp, Wine…) — в
**установленную** систему.

## Что известно

- Только `x86_64` и только UEFI.
- В VirtualBox с графическим контроллером *VMSVGA* в фоновом (headless) режиме
  снимок экрана бывает чёрным — выбирайте **VBoxVGA**.
- VirtualBox на Windows с включённым Hyper-V (WSL2, Docker Desktop,
  «Платформа низкоуровневой оболочки Windows») работает в медленном режиме
  NEM — в `VBox.log` строка «Snail execution mode». В нём прерывания таймера
  почти не доходят до процессора, пока программа крутится в цикле ожидания:
  многопоточные программы (llama.cpp на нескольких ядрах) подвисают, а вместе
  с ними и стол, и ssh. Выход — QEMU или Windows без Hyper-V.
- Сетевые карты: Intel e1000 (82540EM и родственные), virtio-net.

Сообщить о проблеме: [Issues](https://github.com/anomal3/FreeOpenSourceSystemAI/issues).

---

# FossAi live (English)

Boots from the image and **writes nothing to the machine's disks**.
`x86_64`, **UEFI only**.

- **One ISO, two things to do**: the release is a single file. After the boot a start window asks: `Запустить FossAi без установки` (run from the medium, the disk is not touched; highlighted) or `Установить FossAi` (the installer). Arrows/Tab and Enter, or the mouse; the language link is bottom left. Nothing starts by itself while you use the machine; a minute without any input starts the live system.
- **VirtualBox**: *Other/Unknown (64-bit)*, no disk, **Enable EFI**, graphics
  **VBoxVGA**, network adapter **Intel PRO/1000 MT Desktop**, **USB 3.0 (xHCI)**,
  attach the `.iso` as a CD, start (a live CD has no packages yet).
- **USB stick**: the release is an **ISO** (hybrid). Copy it to a Ventoy stick,
  or write it with Rufus in **DD Image mode (NOT "ISO Image mode": that unpacks
  to FAT32 and the heavy packages are lost)**, balenaEtcher, USBImager or `dd`; boot the stick's **UEFI** entry from the boot menu
  (F12/F11/F8/Esc); turn Secure Boot off if it is not listed.
- Idle footprint: about **44 MiB** of RAM in live mode.
- Known: VirtualBox on Windows with Hyper-V enabled (WSL2, Docker Desktop)
  runs in NEM "snail" mode, where timer interrupts barely reach a vCPU spinning
  in user code — multi-threaded programs (llama.cpp on several cores) stall
  together with the desktop and ssh. Use QEMU or a host without Hyper-V.
