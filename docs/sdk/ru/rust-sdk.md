# Rust SDK (коротко)

Кроме C#, у FossAi есть Rust SDK: крейт `fossai-sdk` (окна, рисование, ввод, файлы, диалоги, сведения о системе) и инструмент
`cargo fossai new|build|pack|run|key`. Ему нужны дерево исходников FossAi и Rust nightly, поэтому он **не входит в этот установщик**.

Документация лежит в дереве исходников FossAi:

- `docs/sdk/README.md` - первая программа за 15 минут;
- `docs/sdk/API.md` - обзор модулей;
- `docs/sdk/PACKAGES.md` - формат `.fpk` и разрешения (сторона C# - в [пакетах](packages.md));
- `docs/sdk/COMPAT.md` - правила совместимости;
- `examples/hello` - пример программы.

У C# SDK и Rust SDK общие формат пакета, разрешения и `ApiVersion` (`FossAiRuntime.ApiVersion` = `fossai_sdk::API_VERSION`).
