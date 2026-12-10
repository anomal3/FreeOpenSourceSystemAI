# API SDK (версия 1)

Полный справочник - rustdoc: `cargo doc -p fossai-sdk --no-deps --target x86_64-unknown-none -Zbuild-std=core,alloc`
(или читайте `///`-комментарии в [`crates/fossai-sdk/src`](../../crates/fossai-sdk/src)).
Каждая публичная функция там описана. Здесь - обзор.

Программа - `#![no_std] #![no_main]`, `extern crate alloc;`, точка входа `fossai_sdk::entry!(main);`,
`fn main()` открывает окно через `app::run`.

| Модуль | Что даёт | Файл |
|---|---|---|
| `fossai_sdk` | `API_VERSION`, `Error`, `Result`, `entry!`, `prelude` | [lib.rs](../../crates/fossai-sdk/src/lib.rs) |
| `app` | `run`, `run_with_period`, признак `App` (все события), `SizeLimits`, `log` | [app.rs](../../crates/fossai-sdk/src/app.rs) |
| `ui` | `Surface`, `Rect`, `Color`, `Ctx`, `Role`, `Weight`, `text`, `button`, `card`, `progress`, `hit`, `window_background` | [ui.rs](../../crates/fossai-sdk/src/ui.rs) |
| `input` | `Key::from_code`, `MOD_SHIFT/CTRL/ALT` | [input.rs](../../crates/fossai-sdk/src/input.rs) |
| `notify` | `Banner` (в окне, работает), `post` (системная карточка, с 10.12 через `SYS_NOTIFY`), `notify` (карточка, иначе плашка) | [notify.rs](../../crates/fossai-sdk/src/notify.rs) |
| `tray` | `TrayIcon` (v1: `Unsupported`) | [tray.rs](../../crates/fossai-sdk/src/tray.rs) |
| `dialog` | `FileDialog::open/save/folder`, `poll` -> `Answer` | [dialog.rs](../../crates/fossai-sdk/src/dialog.rs) |
| `fs` | `read`, `read_to_string`, `write`, `exists`, `metadata`, `list`, `create_dir`, `remove`, `rename`, `home_dir` | [fs.rs](../../crates/fossai-sdk/src/fs.rs) |
| `permissions` | `Permission`, `Decision`, `declared`, `check`, `request` | [permissions.rs](../../crates/fossai-sdk/src/permissions.rs) |
| `system` | `api_version`, `abi_version`, `info`, `unix_time`, `monotonic_ms`, `sleep_ms`, буфер обмена, `exit` | [system.rs](../../crates/fossai-sdk/src/system.rs) |
| `raw` | `user_progs`, `user_abi`, `mini_ui` целиком - **без обещаний стабильности** | [raw.rs](../../crates/fossai-sdk/src/raw.rs) |

## Модель программы

`App` - признак с методами по умолчанию: реализуйте только нужные. `draw` рисует
окно целиком (вызывается заново после любого обработчика, вернувшего `true`);
`click`, `click_right`, `drag`, `hover`, `wheel`, `key`/`key_with` - ввод; `step` -
каждые ~30 мс (фоновая работа, опрос диалога); `tick` - раз в период со счётчиками
системы; `size_limits`, `resizable`, `title` - вид окна; `close_requested` - вопрос
«Сохранить?». Размеры - в точках макета: `ctx.px(n)` умножает на масштаб экрана.

## Диалог файла

`FileDialog::open(&[("Текст", &["txt"])])` открывает отдельное окно над вашим;
в `App::step` вызывайте `poll()`, пока не вернёт `Some(Answer)`.

## Ограничения версии 1

См. «Честно о версии 1» в [README.md](README.md): `TrayIcon`, запрос разрешения у
человека. `notify::post` работает с 10.12 (`SYS_NOTIFY`); `system::{os_version, architecture,
machine_name, user_name}` - через `SYS_SYSTEXT`. Для C# - [DOTNET.md](DOTNET.md).
