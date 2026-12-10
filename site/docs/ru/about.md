# О проекте

## Лицензия

FossAi распространяется по лицензии **GNU GPL v3** ([LICENSE](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/LICENSE)).
© 2026 Роман Кощеев ([anomal3](https://github.com/anomal3)), Виталий Ардашов ([gerzoid](https://github.com/gerzoid)).

## Исходный код

- Репозиторий: [anomal3/FreeOpenSourceSystemAI](https://github.com/anomal3/FreeOpenSourceSystemAI).
- Браузер OBSOS: [anomal3/OBSOS](https://github.com/anomal3/OBSOS).
- Что уже сделано и где лежит код — [AGENTS.md](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/AGENTS.md); история работ по дням — [docs/roadmap](https://github.com/anomal3/FreeOpenSourceSystemAI/tree/main/docs/roadmap).
- Где всё началось: [статья на DTF](https://dtf.ru/id549403).

Сборка: нужны Rust nightly (версия в `rust-toolchain.toml`) и QEMU 9.0+ с прошивкой edk2; `cargo xtask run --arch x86_64` собирает и запускает в QEMU.

## Как сообщить об ошибке

- Страница [баг-трекера](https://game.blueboxproduction.ru/bugs/): ошибки группируются по сигнатуре; отчёты приходят из системы (команда `bugreport`, экран паники с дампом) без личных данных — адреса и пути маскируются.
- Без сети: `bugreport save` кладёт подписанный файл `.fbr` на рабочий стол, его можно загрузить на странице трекера.
- Обычные замечания и вопросы — [GitHub Issues](https://github.com/anomal3/FreeOpenSourceSystemAI/issues).

## Планы к 1.0 {#plany-k-10}

Подробный список — [ROADMAP.md](https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/ROADMAP.md). Порядок работ к версии 1.0:

1. **Обновления и восстановление** — проверка здоровья перед подтверждением слота, режим восстановления, отзыв плохого выпуска (сделано, проверяется на железе).
2. **Тесты на настоящих компьютерах** — лаборатория из нескольких машин и PiKVM/Raspberry Pi: сценарии идут на железе так же, как в QEMU.
3. **Аудит безопасности** — свой фаззинг разборщиков, syzkaller по слою Linux, модель угроз; затем внешний аудит (службы RDP, SSH, SMB — первыми).
4. **SDK и документация** — SDK для C# выпущен (v1.0.0); осталось: уведомления и трей для нативных программ, ключ разработчика, SHA-256 файлов в манифесте `.fpk`, шаблоны C.
5. **Драйверы из Linux** — слой совместимости по образцу LinuxKPI (только драйверы с разрешительными лицензиями, первый кандидат — ath9k).
6. Также: видеокарты AMD, Wi-Fi Intel и RDP-клиент, OBS на видеокарте, VLC, снова образы aarch64, локализация интерфейса.
