# Сценарии стенда в GitHub Actions

Workflow `.github/workflows/scenarios.yml` прогоняет `cargo xtask test` в облаке:

- **build** — набор FreeOS (clang/lld 22, sysroot, лёгкие чужие проекты из
  `PORTS`; кеш `ci-toolchain-v1-…` по хешу входов), затем
  `cargo xtask test -a <арх> --build-only`. `target/` и `build/` уходят
  артефактом `built` (tar.zst).
- **shard** (матрица, по умолчанию 6) — `cargo xtask test --shard K/N --skip …
  --results build/test/results-K.tsv --durations .github/ci/durations.tsv
  --chain-groups .github/ci/chain-groups.txt -j 2` под KVM
  (`FREEOS_QEMU_EXTRA=-accel kvm`): одиночные сценарии и короткие куски
  цепочки установленного диска (`install` | `setup-standard` | `setup-minimal`
  | `install4k` `sector4k`), разложенные по секундам из `durations.tsv` на
  N x j слотов (`xtask/src/harness/mod.rs`, `shard`). Кусок `iso-install` +
  ~135 сценариев установленной системы шарды не гоняют — он в двух job ниже.
- **chain-base** — `--segment base`: `iso-install` и остальные имена строки
  `base` в `chain-groups.txt` один раз; диск `build/target-<арх>-<профиль>.img`
  после них (разрежённый tar + zstd) уходит артефактом `chain-disk`, если
  установщик прошёл.
- **chain** (матрица отрезков, `SEGMENTS`) — `--segment K/N`: каждый отрезок на
  своём раннере со своей копии диска базы (нет диска — все сценарии отрезка
  `SKIP`). Сценарии, которым нужно состояние диска от предыдущего (`write` →
  `persist`, цепочка `update-*`, …), и сценарии одного тяжёлого пакета (ставится
  один раз на отрезок) — строки `group` в `chain-groups.txt`; группы и
  остальные сценарии раскладываются по секундам `durations.tsv` (длинные
  первыми, в наименее загруженный отрезок), внутри отрезка — порядок
  объявления, то есть отрезок всегда подпоследовательность прежней цепочки
  (`xtask/src/harness/chain.rs`). План без запуска:
  `cargo xtask test -a x86_64 --chain-groups .github/ci/chain-groups.txt --segment 1/14 --durations .github/ci/durations.tsv --dry-run`.
  Один гость на раннер (`-j 1`), сроки ожиданий как при `-j 2`
  (`FREEOS_TEST_PATIENCE=2`).
  Новый сценарий установленного диска сам попадает в отрезок; если ему нужно
  то, что оставил другой, — допишите их одной строкой `group`.
  Обновить секунды: `bash .github/ci/durations.sh <run id>` (сливает со старым
  файлом: удачный прогон задаёт значение, провал старое не портит).
  Новый push в ветку отменяет прогон прошлого push (`concurrency`), ручной запуск — нет.
- **summary** — таблица ok/ПРОВАЛ в Summary прогона (шард K, `0` — база, `sK` —
  отрезок); журналы и снимки упавших — артефакты `logs-K`, `logs-base`, `logs-sK`.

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
