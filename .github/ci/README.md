# Сценарии стенда в GitHub Actions

Workflow `.github/workflows/scenarios.yml` прогоняет `cargo xtask test` в облаке:

- **build** — набор FreeOS (clang/lld 22, sysroot, лёгкие чужие проекты из
  `PORTS`; кеш `ci-toolchain-v1-…` по хешу входов), затем
  `cargo xtask test -a <арх> --build-only`. `target/` и `build/` уходят
  артефактом `built` (tar.zst).
- **shard** (матрица, по умолчанию 18) — `cargo xtask test --shard K/N --skip …
  --results build/test/results-K.tsv -j 2` под KVM (`FREEOS_QEMU_EXTRA=-accel kvm`).
  Цепочка установленного диска режется на куски, каждый начинается с повторного
  `install` (`xtask/src/harness/mod.rs`, функция `shard`; план без запуска:
  `cargo xtask test -a x86_64 --shard 3/18 --dry-run`).
- **summary** — таблица ok/ПРОВАЛ в Summary прогона; журналы и снимки упавших
  шардов — артефакты `logs-K`.

Запуск: push в `main`, `wip/**`, `ci/**` или вручную
`gh workflow run scenarios.yml --ref <ветка> -f scenarios=boot,install -f profile=release`.

## Тяжёлые пакеты (`heavy-scenarios.txt`, `heavy.sh`)

Debian, Chromium, Wine, Proton (+Trackmania), OBS, VLC, Rupor, Node.js, Java,
OBSOS, Craft и Mono в облаке не собираются. Их сценарии пропускаются, если нет
файлов группы; в Summary есть таблица «Пропущены».

Чтобы они шли, владелец выкладывает готовые пакеты со своего ПК в выпуск
`test-deps` (Git Bash в корне репозитория):

```
bash .github/ci/pack-test-deps.sh
gh release create test-deps --prerelease --title "Test packages for CI" --notes "Heavy packages for the scenario run in GitHub Actions" build/test-deps/*.tar.gz
# обновить позже:
gh release upload test-deps build/test-deps/*.tar.gz --clobber
```

Job build скачивает `deps-<арх>-*.tar.gz`, распаковывает в корень и ставит
`FOSSAI_WITH_*` групп, чьи файлы на месте. Ключей подписи там нет; архив
больше 2 ГиБ (предел ассета) скрипт не выкладывает — такую группу
(вероятно, Proton) пришлось бы делить или держать вне облака.

Замечание: публикация выпуска запускает `notify-rupor.yml` (одно сообщение в
канал); чтобы молчал, можно добавить в него `if: github.event.release.tag_name != 'test-deps'`.
