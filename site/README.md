# Сайт FossAi (https://fossai-os.github.io)

MkDocs + Material for MkDocs + mkdocs-static-i18n. Два языка: русский (основной, в корне) и английский (`/en/`), тёмная/светлая тема, поиск. Версии закреплены в `requirements.txt` (mkdocs 1.6.1: Material пока не работает с MkDocs 2).

## Устройство

- `mkdocs.yml` - настройки и навигация (заголовки английской версии - `nav_translations`).
- `docs/ru/`, `docs/en/` - страницы: `index.md` (О FossAi), `install.md` (Установка), `about.md` (О проекте). Правятся руками.
- `docs/assets/extra.css` - стили. Правится руками.
- **Генерируется `sync.py`** (в `.gitignore`, руками не править): `docs/{ru,en}/sdk/` - копия `docs/sdk/{ru,en}` из корня репозитория (раздел «Для разработчиков»; убирается строка переключателя языка, ссылки на файлы вне SDK ведут на GitHub) и `docs/assets/screens/*.jpg` - снимки экрана, сжатые до 1280 px (список `SCREENS` в `sync.py`: `docs/screenshots` и `photos/tests`).
- `deploy/pages.yml` - workflow для репозитория fossai-os/fossai-os.github.io.

## Локальная сборка (из корня репозитория)

```bat
C:\Python314\python.exe -m venv build\site-venv
build\site-venv\Scripts\python.exe -m pip install -r site\requirements.txt
build\site-venv\Scripts\python.exe site\sync.py
build\site-venv\Scripts\python.exe -m mkdocs build -f site\mkdocs.yml -d ..\build\site-out
build\site-venv\Scripts\python.exe -m mkdocs serve -f site\mkdocs.yml
```

`-d` считается от папки `site/`, поэтому `..\build\site-out`. В `mkdocs.yml` стоит `strict: true`: битая ссылка или предупреждение останавливают сборку. Сделали новую страницу SDK в `docs/sdk/` - добавьте её в `nav` обоих языков (имена файлов одинаковые).

## Как устроен выпуск

Репозиторий fossai-os/fossai-os.github.io содержит только `.github/workflows/pages.yml` (копия `deploy/pages.yml`). Workflow по push, раз в сутки (03:17 UTC) и вручную: берёт публичный anomal3/FreeOpenSourceSystemAI (main), ставит зависимости, зовёт `site/sync.py`, собирает сайт и публикует через `actions/deploy-pages`. Поэтому SDK-документация и снимки обновляются сами, как только попадают в main. Токены не нужны. Включить один раз: Settings -> Pages -> Source: **GitHub Actions**.

Ссылки на выпуски (v0.9.1168, sdk-v1.0.0) и статус в `docs/*/index.md` обновляются вручную при новом выпуске.
