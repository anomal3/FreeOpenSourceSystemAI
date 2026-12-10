# FossAi SDK: первая программа за 15 минут

SDK (`API_VERSION = 1`) позволяет написать программу для FossAi, не зная
внутренностей ОС: окно, рисование, ввод, файлы, диалог выбора файла,
информация о системе. Состав:

- крейт [`crates/fossai-sdk`](../../crates/fossai-sdk) - библиотека (тонкий фасад над тем, чем собраны «Файлы», «Блокнот» и другие программы системы);
- инструмент [`tools/cargo-fossai`](../../tools/cargo-fossai) - `cargo fossai new|build|pack|run|key`;
- пример [`examples/hello`](../../examples/hello) - окно с текстом и кнопкой, по кнопке - уведомление.

Справочник: [API.md](API.md). Формат пакета и разрешения: [PACKAGES.md](PACKAGES.md).
Правила совместимости: [COMPAT.md](COMPAT.md).

## 1. Установка (один раз)

Нужны: дерево FossAi (этот репозиторий), Rust `nightly` (его выберет `rust-toolchain.toml`
репозитория и проекта), компоненты `rust-src`.

```text
cd <FossAi>
cargo install --path tools/cargo-fossai          # даёт подкоманду `cargo fossai`
cargo fossai key                                  # ключ разработчика ~/.fossai/dev-key (один раз)
```

Дерево инструмент находит сам: `--sdk <путь>`, `$FOSSAI_ROOT`, `~/.fossai/root`
(файл с путём), либо поднимаясь по каталогам от проекта.

## 2. Новый проект

```text
cargo fossai new demo
cd demo
```

Появятся `Cargo.toml` (зависимость `fossai-sdk` по пути), `rust-toolchain.toml`,
`fossai.toml` (манифест пакета) и `src/main.rs` (окно с кнопкой).

## 3. Сборка

```text
cargo fossai build            # отладочная
cargo fossai build --release  # меньше и быстрее
cargo fossai build --arch aarch64
```

Это тот же способ, что у программ системы (`cargo xtask build`): таргет
`x86_64-unknown-none` / `aarch64-unknown-none`, `-Zbuild-std`, компоновочный сценарий
`crates/user-progs/user.ld`, позиционно-независимый образ. Первая сборка долгая
(пересобираются `core` и `alloc`), следующие быстрые.

## 4. Пакет

```text
cargo fossai pack --unsigned   # target/fossai/demo-0.1.0.fpk, без подписи
cargo fossai pack              # подписан вашим ключом разработчика
```

Подписанный вашим ключом пакет система поставит, только если открытый ключ
(`cargo fossai key` печатает строку `ed25519 <hex>`) есть в её `/os-keys`. Для
первой пробы берите `--unsigned`: `pkg` ставит такой пакет, предупредив
«is not signed». Подробности - в [PACKAGES.md](PACKAGES.md).

## 5. Запуск и установка на машине

```text
cargo fossai run              # печатает шаги; `--launch` ещё и стартует QEMU
```

Шаги:

```text
cd <FossAi>
cargo xtask run --installed --ssh                      # установленная система в QEMU, SSH на 127.0.0.1:2222
scp -P 2222 target/fossai/demo-0.1.0.fpk roman@127.0.0.1:/tmp/
ssh -p 2222 roman@127.0.0.1 "pkg install /tmp/demo-0.1.0.fpk"
```

Программа появится в «Пуске» (поле `start=` манифеста) и лежит в `/opt/demo/bin/demo`.
На реальной машине: положите `.fpk` на флешку и выполните `pkg install /media/demo-0.1.0.fpk`.
Удалить: `pkg remove demo`, список: `pkg list`.

## Что дальше

Откройте `examples/hello/src/main.rs`; события ввода - методы `App`; рисуйте
только функциями из `fossai_sdk::ui`, чтобы программа следовала теме и масштабу.
Программы на Си и любой язык с ABI Linux - в [COMPAT.md](COMPAT.md).

## Честно о версии 1

- Уведомление системной карточкой и значок в трее **пока недоступны** программам
  (нет системного вызова): `notify::post` и `TrayIcon::create` отвечают
  `Error::Unsupported`; работает `notify::Banner` - плашка в своём окне.
- Запроса разрешения у человека во время работы нет: `permissions::request` смотрит
  на манифест установленного пакета.
- Шаблона на Си и на C#/WinForms в `cargo fossai new` нет (см. COMPAT.md, как
  собирать Си через `freeos-cc`).
