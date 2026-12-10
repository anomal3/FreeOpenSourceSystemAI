#!/usr/bin/env python3
"""Готовит исходники сайта: копирует docs/sdk/{ru,en} и снимки экрана в site/docs.

Запуск из корня репозитория: python site/sync.py
Скопированное лежит в .gitignore и пересоздаётся при каждой сборке.
Нужен Pillow (site/requirements.txt).
"""
import re
import shutil
import sys
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SITE_DOCS = ROOT / "site" / "docs"
REPO_BLOB = "https://github.com/anomal3/FreeOpenSourceSystemAI/blob/main/"

# Снимки: имя на сайте -> файл (относительно корня репозитория).
SCREENS = {
    "start-menu": "docs/screenshots/start-menu.jpg",
    "files": "docs/screenshots/files.jpg",
    "settings-wifi": "docs/screenshots/settings-wifi.jpg",
    "installer": "docs/screenshots/installer.jpg",
    "obsos": "docs/screenshots/obsos.jpg",
    "obs-studio": "docs/screenshots/obs-studio.jpg",
    "freedoom": "docs/screenshots/freedoom.jpg",
    "iso-choice": "photos/tests/iso-choice-x86_64-release-iso-choice-cd-live.png",
    "oobe": "photos/tests/oobe-x86_64-release-oobe-03-account.png",
    "settings-update": "photos/tests/driver-edu-x86_64-release-settings-update-drivers.png",
    "sdk-cs": "photos/tests/sdk-cs-x86_64-release-sdk-cs-window.png",
    "chromium": "photos/tests/chromium-window-x86_64-release-chromium-maximized.png",
}
MAX_W = 1280

LINK = re.compile(r"(?<!\!)\[([^\]]*)\]\(([^)\s]+)\)")
SWITCHER = re.compile(r"\.\./(en|ru)/README\.md")


def fix_links(text: str, src_file: Path, src_root: Path, dst_root: Path) -> str:
    """Убирает переключатель языка; ссылки на файлы вне SDK ведёт на GitHub."""
    out, fence = [], False
    for line in text.splitlines():
        if line.lstrip().startswith("```"):
            fence = not fence
        if not fence and SWITCHER.search(line):
            continue  # строка «Язык: English | Русский» - язык переключает сам сайт

        def repl(m):
            label, url = m.group(1), m.group(2)
            if re.match(r"^(https?:|mailto:|#)", url):
                return m.group(0)
            path, _, frag = url.partition("#")
            target = (src_file.parent / path).resolve()
            try:
                target.relative_to(src_root)
                return m.group(0)  # внутри SDK - как есть
            except ValueError:
                pass
            try:
                rel = target.relative_to(ROOT).as_posix()
            except ValueError:
                return m.group(0)
            if (ROOT / rel).exists():
                return f"[{label}]({REPO_BLOB}{rel}{'#' + frag if frag else ''})"
            return m.group(0)

        out.append(LINK.sub(repl, line) if not fence else line)
    return "\n".join(out) + "\n"


def sync_sdk() -> int:
    n = 0
    for lang in ("ru", "en"):
        src = ROOT / "docs" / "sdk" / lang
        dst = SITE_DOCS / lang / "sdk"
        if dst.exists():
            shutil.rmtree(dst)
        for f in sorted(src.rglob("*")):
            if f.is_dir():
                continue
            out = dst / f.relative_to(src)
            out.parent.mkdir(parents=True, exist_ok=True)
            if f.suffix == ".md":
                out.write_text(
                    fix_links(f.read_text(encoding="utf-8"), f, src.resolve(), dst),
                    encoding="utf-8",
                )
            else:
                shutil.copy2(f, out)
            n += 1
    return n


def sync_screens() -> int:
    # The compressed screenshots are committed (site/docs/assets/screens):
    # photos/tests is not in git, so CI keeps the committed copies and a
    # developer machine refreshes them from fresh scenario shots.
    dst = SITE_DOCS / "assets" / "screens"
    dst.mkdir(parents=True, exist_ok=True)
    for name, rel in SCREENS.items():
        src = ROOT / rel
        if not src.exists():
            if (dst / f"{name}.jpg").exists():
                continue
            sys.exit(f"sync.py: нет снимка {rel} и нет готового {name}.jpg")
        im = Image.open(src).convert("RGB")
        if im.width > MAX_W:
            im = im.resize((MAX_W, round(im.height * MAX_W / im.width)), Image.LANCZOS)
        im.save(dst / f"{name}.jpg", "JPEG", quality=80, optimize=True, progressive=True)
    return len(SCREENS)


if __name__ == "__main__":
    print(f"sdk: {sync_sdk()} файлов, снимков: {sync_screens()}")
