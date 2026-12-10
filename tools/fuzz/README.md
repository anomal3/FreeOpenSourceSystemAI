# Фаззинг разборщиков

Движок, образцы и цели живут в `crates/fuzz` (крейт `freeos-fuzz`, член
основного workspace, только для хоста): отдельный крейт в `tools/fuzz` дублировал
бы готовый движок, поэтому здесь только инструкция.

Свой генератор без libFuzzer: `splitmix64` с зерном, порча (флипы битов,
вставки и удаления, «интересные» числа 0/0xff/0x7fffffff/длины), образцы строятся
кодом проекта, паника ловится `catch_unwind`, зависание — сторожем (1,5 с на
вход). Профиль `dev`: `overflow-checks` и `debug-assertions` включены.

## Цели

`ext2`, `ext2-fsck`, `btrfs`, `x509`, `x509-pem`, `tls`, `aml`, `usb-hid`, `fpk`,
`clr-meta`, `http` и вторая волна (`crates/fuzz/src/more.rs`): `fzc`, `iso9660`,
`edid`, `ssh` (пакеты, KEXINIT, обмен ключами, вход, SFTP), `smb` (заголовок,
NTLM, SPNEGO, RPC, каталоги, имена LAN, весь сеанс клиента), `rdp` (X.224, MCS,
Client Info, Confirm Active, ввод, CredSSP/NTLM, каналы, TLS-сервер), `wpa`,
`osupdate` (индекс, каталог драйверов, `/os-keys`, подпись). У целей с несколькими
разборщиками первый байт входа — номер роли.

## Запуск

Всё в `build\`, чтобы не мешать другим сборкам (на ПК, в cmd):

```
set PATH=%USERPROFILE%\.cargo\bin;%PATH%
set "CARGO_TARGET_DIR=build\fuzz-target"
cargo build -p freeos-fuzz --bin fuzz

build\fuzz-target\debug\fuzz.exe                  :: список целей
build\fuzz-target\debug\fuzz.exe smb 300          :: одна цель, 300 с
build\fuzz-target\debug\fuzz.exe all 120 42       :: все цели по 120 с, зерно 42
```

Падающий вход пишется в `build\fuzz\crashes\<цель>\<зерно>-<итерация>.bin`;
код возврата 1. То же по числу итераций: `cargo xtask fuzz -t smb -s 3 -i 20000`
(отчёт называет зерно и итерацию, по ним вход получается снова без файла).

## Тесты

`cargo test -p freeos-fuzz`: короткий прогон всех целей (`tests/parsers.rs`),
проверка, что образцы доходят вглубь (`tests/seeds_deep.rs`), и найденные
падения как постоянные тесты (`tests/regressions.rs`).

## Новая цель

Функция `fn(&[u8])`, обязанная вернуть на любых байтах; образцы — функция,
возвращающая правильные байты (строить кодом проекта, детерминированно). Если
формат начинается с контрольной суммы, пересчитывать её внутри цели (см. `fzc`,
`edid`). Добавить запись в `TARGETS` (`targets.rs`) и проверку образца в
`tests/seeds_deep.rs`.
