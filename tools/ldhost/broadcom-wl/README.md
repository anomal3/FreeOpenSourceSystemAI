# Broadcom wl в драйвер-хосте (несвободный компонент `broadcom-wl`, 21.12)

Закрытый драйвер Wi-Fi Broadcom **wl** (broadcom-sta, «Broadcom 802.11 Linux STA
driver», версия **6.30.223.271**) для карт, у которых открытого драйвера нет нигде -
**BCM43142** (`14e4:4365`, ноутбуки Sony VAIO, Dell, HP), **BCM4352** (`43b1`),
**BCM4360** (`43a0`) - и для карт b43, которого в FossAi нет (4311, 4312, 4315,
4321/4322 `4328`-`432d`, 4331, 43227/43228 `4358`/`4359`). Карты brcmsmac (4313, 43224,
43225) ведёт открытый brcmsmac пакета `ldhost-wifi`.

## Что здесь лежит и под какой лицензией

| Что | Откуда | Лицензия |
|---|---|---|
| `src/` - открытая часть драйвера (OSL `src/shared/linux_osl.c`, `src/wl/sys/wl_linux.c`, `wl_cfg80211_hybrid.c`, заголовки) | архив Broadcom `hybrid-v35_64-nodebug-pcoem-6_30_223_271.tar.gz` (= `amd64/` Debian `broadcom-sta_6.30.223.271.orig.tar.xz`) с **всеми 48 патчами Debian** `broadcom-sta 6.30.223.271-33` (sid, применены без конфликтов) | ISC («Permission to use, copy, modify, and/or distribute this software for any purpose…»), `ieee80211_radiotap.h` - BSD; `src/include/lib80211.h` (добавлен патчем Debian 31) - GPL-2.0 из Linux |
| `debian-patches/` - эти патчи и `series` | `broadcom-sta_6.30.223.271-33.debian.tar.xz` (SHA-256 `0df0e46d17a6237bc4e1f2aadde127e56ac460d92c633f60972cfb19d24b92b2`) | `debian/*` - public domain (`debian/copyright`) |
| `ldh_wl.c` - загрузчик закрытого объекта и заглушки его функций | наш | GPL-2.0-only |
| `Makefile`, `MODULES` | наши | GPL-2.0-only |

**Закрытой части здесь нет и в пакетах FossAi нет**: `lib/wlc_hybrid.o_shipped`
(7 350 128 байт, SHA-256 `352a6e349f74c69b78e76f68c63752c99b8f6b22dc942af531b754211d7f4743`,
ELF64 relocatable x86-64, GCC 4.4.7) скачивает машина пользователя.

## Почему так: лицензия Broadcom

`lib/LICENSE.txt` архива (дословно та же в `debian/copyright` пакета Debian non-free
`broadcom-sta`, https://sources.debian.org/src/broadcom-sta/6.30.223.271-23/debian/copyright/):

> 2.1. License Grants. … Broadcom hereby grants to Licensee a non-exclusive,
> non-transferable, royalty-free license (i) to use and integrate the Software in
> conjunction with any other software; and (ii) to reproduce and distribute the
> Software complete, unmodified and only for use with a Broadcom Product.
>
> 2.3. Restriction on Distribution. Licensee shall only distribute the Software (a)
> under the terms of this Agreement and a copy of this Agreement accompanies such
> distribution, and (b) agrees to defend and indemnify Broadcom and its licensors …
>
> 2.6. … Licensee shall not … (ii) attempt to reverse engineer, decompile or
> disassemble any portion of the Software

Раздавать сам объект **можно** - целиком, без изменений, только для карт Broadcom, с
текстом соглашения и **с обязательством возместить Broadcom убытки** (так делают Debian
non-free `broadcom-sta-dkms` и Ubuntu restricted `bcmwl-kernel-source`: они раздают
архив, а модуль собирается на машине пользователя). Раздавать **готовый драйвер-хост с
объектом внутри** нельзя: хост - GPL-2.0 (слой и cfg80211 из Linux), а GPL-2.0 не
разрешает распространять его вместе с несвободным кодом в одной программе. Поэтому:

1. пакет `broadcom-wl` - только открытое (хост варианта `wl` + `fetch.cfg`);
2. машина пользователя после согласия человека с лицензией (окно UAC) скачивает архив с
   сайта Broadcom, сверяет SHA-256 и кладёт объект в `/var/lib/broadcom-wl/`;
3. хост загружает объект при запуске (`ldh_wl.c`) - совмещение происходит только на
   машине пользователя, у которой есть собственная лицензия Broadcom.

Мы не меняем объект (2.1) и не разбираем его (2.6): загрузчик делает только то, что
делает компоновщик или загрузчик модулей Linux - кладёт секции в память и вписывает
адреса по таблице перемещений.

## Как устроено

- **Сборка**: `FOSSAI_LDHOST_WIFI=wl` - стек хоста `hwsim` (cfg80211, mac80211,
  mac80211_hwsim - их держит мост `compat/src/wifi.c`) и модули `MODULES` этого каталога:
  `wlblob` (`ldh_wl.c`, раньше `wl`) и `wl` (`-DUSE_CFG80211 -mstackrealign`; без
  wireless extensions `wl_iw.c`). Пакет - `xtask/src/broadcom_wl.rs`, каталог компонентов
  выпуска - `xtask/src/components.rs`.
- **Загрузчик** (`ldh_wl.c`): объект собран с `-mcmodel=kernel` - 5 808 перемещений
  `R_X86_64_32S` требуют адрес в 32 битах со знаком, поэтому секции ложатся **ниже 2 ГиБ**
  (`ldh_host_map_low`: подсказка адреса `SYS_MMAP`, с 21.12 ядро пускает родную
  программу в нижнюю область, `crates/kernel/src/user/mod.rs` `reserve_hinted`; код -
  в памяти `MAP_JIT`, W^X сохраняется). 85 неопределённых символов объекта - только
  OSL (`osl_*`) и `wl_*` открытой части, ни одной функции Linux; вызовы идут через
  заглушки `jmp *адрес` рядом с кодом (хост лежит выше 512 ГиБ, 32-битный `call` до
  него не достаёт); единственная переменная, `g_assert_type`, - копией рядом. Типы
  перемещений: `R_X86_64_64`, `PC32`, `32S` (41 351 штука). 41 функцию объекта, которые
  зовёт открытая часть (`wlc_attach`, `wlc_ioctl`, …), хост держит заглушками
  `jmp *указатель`; без объекта они отвечают 0.
- **Мост**: wl - fullmac-драйвер (свой `cfg80211_ops`: scan, connect, add_key, …),
  ядро говорит с ним кольцом LDW1, как с brcmfmac; имя кольца - `broadcom-wl (linux)`
  (`WIFIDEV_DRIVER_BROADCOM_WL` = 12).
- **Проверка без карты**: `/opt/broadcom-wl/bin/ldhost wl-selftest` - загрузить объект и
  спросить его `wlc_chipmatch` про 4365, 43b1, 4727 и чужую карту (сценарий
  `broadcom-wl`). На сервере разработки (Linux x86-64) тот же `ldh_wl.c` загрузил
  настоящий объект и `wlc_chipmatch` ответил 1 для 4365/4727/43b1/43a0/4331/4313 и 0
  для 1234.

## Где лежит и как ставится (23.12)

- Открытая часть (`bin/ldhost` варианта `wl` и `fetch.cfg`) есть на каждом выпускном ISO
  (`FREEOS/PKG/BCMWL`, на установленной системе `/media/broadcom-wl-6.30.fpk`) и в каталоге
  загружаемых программ с `kind=driver` и списком карт.
- Служба `drvd` сама её не ставит: у карты состояние `licence`, одно уведомление, а
  «Диспетчер устройств › Драйвер › Установить драйвер Broadcom» показывает лицензию и
  ставит после согласия.
- Без сети: скачать `hybrid-v35_64-nodebug-pcoem-6_30_223_271.tar.gz` на другом компьютере
  (адреса - в `fetch.cfg`), положить в корень флешки и вставить её; служба сверит SHA-256 и
  закончит установку сама (сценарий `driver-wl-offline`).
