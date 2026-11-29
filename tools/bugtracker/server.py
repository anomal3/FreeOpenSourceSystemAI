#!/usr/bin/env python3
# Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
# Этот файл является частью FreeOpenSourceSystemAI.
# Программа распространяется на условиях GNU General Public License v3.
"""FreeOS bug tracker: an open list of the reports FreeOS machines send.

The OS (/bin/bugreport) posts JSON to ``/bugs/api/report`` when the owner
allowed diagnostics (/etc/privacy.cfg ``diagnostics=on``): a hardware profile
on the first start, a line ``crashed:`` from the journal, a kernel panic dump
after the next boot, or a report written by hand. Anyone can read the list:
the reports carry no personal data by design (the client strips it, and this
server masks MAC/IP/e-mail addresses it still finds, as a second fence).

Only the Python standard library: one file, one systemd unit, an SQLite
database and a directory of dumps under ``--data``. nginx proxies
``https://game.blueboxproduction.ru/bugs/`` to ``127.0.0.1:<port>/`` (the
prefix is stripped) and passes the client address in ``X-Real-IP``; the
address is used for the rate limit in memory and never written down.

Identical failures are grouped by a signature: the kind plus the title with
addresses, numbers and pids taken out, so ``crashed: foo (page fault at
0x7f00...)`` from a hundred machines is one line with a counter.

Optional: with ``GITHUB_TOKEN`` (and ``GITHUB_REPO``) in the environment a new
group is also opened as a GitHub issue. The token lives only on the server
(``/etc/freeos-bugs.env``, mode 600) and never in the OS image.
"""

import argparse
import hashlib
import html
import json
import os
import re
import sqlite3
import threading
import time
import urllib.parse
import urllib.request
from http import HTTPStatus
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MAX_BODY = 512 * 1024
MAX_TITLE = 300
MAX_TEXT = 64 * 1024
KINDS = ("hardware", "crash", "panic", "manual")
KIND_NAMES = {
    "hardware": "Оборудование",
    "crash": "Сбой программы",
    "panic": "Паника ядра",
    "manual": "Отчёт пользователя",
}
# Per address: at most this many reports per window.
RATE = [(60, 6), (3600, 40)]
# All addresses together, per day: a flood must not fill the disk.
DAILY_CAP = 5000
PAGE = 50
PUBLIC_URL = os.environ.get("PUBLIC_URL", "https://game.blueboxproduction.ru/bugs/")

SCHEMA = """
CREATE TABLE IF NOT EXISTS groups (
    sig TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    count INTEGER NOT NULL DEFAULT 0,
    issue TEXT
);
CREATE TABLE IF NOT EXISTS reports (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    received INTEGER NOT NULL,
    kind TEXT NOT NULL,
    sig TEXT NOT NULL REFERENCES groups(sig),
    title TEXT NOT NULL,
    install TEXT,
    os_version TEXT, os_build TEXT, os_edition TEXT, os_arch TEXT,
    hardware TEXT,
    components TEXT,
    text TEXT,
    dump_size INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS reports_sig ON reports(sig, id);
CREATE INDEX IF NOT EXISTS reports_received ON reports(received);
"""

# ── Personal data: the second fence ──────────────────────────────────────────

MAC = re.compile(r"\b([0-9A-Fa-f]{2})[:-]([0-9A-Fa-f]{2})[:-]([0-9A-Fa-f]{2})[:-]([0-9A-Fa-f]{2})[:-]([0-9A-Fa-f]{2})[:-]([0-9A-Fa-f]{2})\b")
IPV4 = re.compile(r"(?<![\d.])((?:25[0-5]|2[0-4]\d|1?\d?\d)(?:\.(?:25[0-5]|2[0-4]\d|1?\d?\d)){3})(?![\d.])")
EMAIL = re.compile(r"\b[\w.+-]+@[\w-]+(?:\.[\w-]+)+\b")
HOME = re.compile(r"/home/[^/\s]+")


def scrub(text):
    """Mask what looks like a MAC, an IPv4 or e-mail address, a home path."""
    if not isinstance(text, str):
        return text
    text = MAC.sub(lambda m: f"{m.group(1)}:{m.group(2)}:{m.group(3)}:xx:xx:xx", text)

    def ip(m):
        value = m.group(1)
        # Loopback and the zero address are not anybody's.
        if value.startswith("127.") or value == "0.0.0.0":
            return value
        return "x.x.x.x"

    text = IPV4.sub(ip, text)
    text = EMAIL.sub("<e-mail>", text)
    text = HOME.sub("/home/<user>", text)
    return text


def scrub_tree(value, depth=0):
    if depth > 8:
        return None
    if isinstance(value, str):
        return scrub(value)[:4096]
    if isinstance(value, (int, float, bool)) or value is None:
        return value
    if isinstance(value, list):
        return [scrub_tree(v, depth + 1) for v in value[:512]]
    if isinstance(value, dict):
        out = {}
        for k, v in list(value.items())[:256]:
            key = str(k)[:64]
            # Serial numbers and UUIDs are refused by name, whatever the client did.
            if re.search(r"serial|uuid|asset|mac_full|hostname|user", key, re.I):
                continue
            out[key] = scrub_tree(v, depth + 1)
        return out
    return None


def signature(kind, title):
    """Group key: the title without the parts that differ between runs."""
    norm = title.lower()
    norm = re.sub(r"0x[0-9a-f]+", "0x?", norm)
    norm = re.sub(r"\b[0-9a-f]{8,}\b", "?", norm)
    norm = re.sub(r"\b(pid|tid|task)[ =:]*\d+", r"\1 ?", norm)
    norm = re.sub(r"\d+", "#", norm)
    norm = re.sub(r"\s+", " ", norm).strip()
    return hashlib.sha256(f"{kind}\n{norm}".encode()).hexdigest()[:16]


# ── Storage ──────────────────────────────────────────────────────────────────


class Store:
    def __init__(self, data):
        self.data = data
        self.dumps = os.path.join(data, "dumps")
        os.makedirs(self.dumps, exist_ok=True)
        self.lock = threading.Lock()
        self.db = sqlite3.connect(os.path.join(data, "bugs.db"), check_same_thread=False)
        self.db.row_factory = sqlite3.Row
        self.db.executescript(SCHEMA)
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.commit()

    def add(self, report):
        now = int(time.time())
        kind = report["kind"]
        title = report["title"]
        sig = signature(kind, title)
        os_info = report.get("os") or {}
        dump = report.get("dump")
        with self.lock:
            cur = self.db.cursor()
            new_group = cur.execute("SELECT 1 FROM groups WHERE sig=?", (sig,)).fetchone() is None
            if new_group:
                cur.execute(
                    "INSERT INTO groups(sig, kind, title, first_seen, last_seen, count) VALUES(?,?,?,?,?,0)",
                    (sig, kind, title, now, now),
                )
            cur.execute("UPDATE groups SET last_seen=?, count=count+1 WHERE sig=?", (now, sig))
            cur.execute(
                "INSERT INTO reports(received, kind, sig, title, install, os_version, os_build, os_edition, os_arch,"
                " hardware, components, text, dump_size) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                (
                    now, kind, sig, title,
                    report.get("install"),
                    os_info.get("version"), os_info.get("build"), os_info.get("edition"), os_info.get("arch"),
                    json.dumps(report.get("hardware"), ensure_ascii=False) if report.get("hardware") is not None else None,
                    json.dumps(report.get("components"), ensure_ascii=False) if report.get("components") is not None else None,
                    report.get("text"),
                    len(dump.encode()) if dump else 0,
                ),
            )
            rid = cur.lastrowid
            self.db.commit()
        if dump:
            with open(os.path.join(self.dumps, f"{rid}.txt"), "w", encoding="utf-8") as f:
                f.write(dump)
        return rid, sig, new_group

    def count_since(self, since):
        with self.lock:
            return self.db.execute("SELECT COUNT(*) FROM reports WHERE received>=?", (since,)).fetchone()[0]

    def groups(self, kind=None, offset=0):
        with self.lock:
            if kind:
                rows = self.db.execute(
                    "SELECT * FROM groups WHERE kind=? ORDER BY last_seen DESC LIMIT ? OFFSET ?", (kind, PAGE, offset)
                ).fetchall()
            else:
                rows = self.db.execute("SELECT * FROM groups ORDER BY last_seen DESC LIMIT ? OFFSET ?", (PAGE, offset)).fetchall()
            return [dict(r) for r in rows]

    def group(self, sig):
        with self.lock:
            g = self.db.execute("SELECT * FROM groups WHERE sig=?", (sig,)).fetchone()
            if g is None:
                return None, []
            reports = self.db.execute(
                "SELECT id, received, os_version, os_build, os_arch, dump_size FROM reports WHERE sig=? ORDER BY id DESC LIMIT 200",
                (sig,),
            ).fetchall()
            return dict(g), [dict(r) for r in reports]

    def report(self, rid):
        with self.lock:
            r = self.db.execute("SELECT * FROM reports WHERE id=?", (rid,)).fetchone()
            return dict(r) if r else None

    def set_issue(self, sig, url):
        with self.lock:
            self.db.execute("UPDATE groups SET issue=? WHERE sig=?", (url, sig))
            self.db.commit()

    def stats(self):
        with self.lock:
            rows = self.db.execute("SELECT kind, COUNT(*), SUM(count) FROM groups GROUP BY kind").fetchall()
            return {r[0]: (r[1], r[2]) for r in rows}


# ── Validation ───────────────────────────────────────────────────────────────


def clip(value, limit):
    if value is None:
        return None
    if not isinstance(value, str):
        value = str(value)
    return value[:limit]


def validate(body):
    """The report as stored, or an error text."""
    try:
        data = json.loads(body.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as err:
        return None, f"not JSON: {err}"
    if not isinstance(data, dict):
        return None, "the body must be a JSON object"
    kind = data.get("kind")
    if kind not in KINDS:
        return None, f"kind must be one of {', '.join(KINDS)}"
    title = clip(data.get("title"), MAX_TITLE) or ""
    title = scrub(title.replace("\n", " ").strip())
    if not title:
        title = KIND_NAMES[kind]
    os_info = data.get("os") if isinstance(data.get("os"), dict) else {}
    os_info = {k: clip(os_info.get(k), 64) for k in ("version", "build", "edition", "arch")}
    install = clip(data.get("install"), 64)
    if install and not re.fullmatch(r"[0-9a-fA-F]{8,64}", install):
        install = None
    # Stored as a hash: enough to count machines, not enough to follow one.
    if install:
        install = hashlib.sha256(("freeos-install\n" + install.lower()).encode()).hexdigest()[:16]
    components = data.get("components")
    if not isinstance(components, list):
        components = None
    else:
        components = [clip(scrub(str(c)), 64) for c in components[:64]]
    dump = data.get("dump")
    if dump is not None and not isinstance(dump, str):
        dump = None
    return {
        "kind": kind,
        "title": title,
        "os": os_info,
        "install": install,
        "hardware": scrub_tree(data.get("hardware")) if data.get("hardware") is not None else None,
        "components": components,
        "text": scrub(clip(data.get("text"), MAX_TEXT)),
        "dump": scrub(dump) if dump else None,
        # `bugreport ping` (the QEMU scenario): checked like any report, answered, not kept.
        "test": data.get("test") is True,
    }, None


# ── Rate limit (memory only) ─────────────────────────────────────────────────


class Limiter:
    def __init__(self):
        self.lock = threading.Lock()
        self.seen = {}

    def allow(self, addr):
        now = time.time()
        longest = max(w for w, _ in RATE)
        with self.lock:
            times = [t for t in self.seen.get(addr, []) if now - t < longest]
            for window, limit in RATE:
                if sum(1 for t in times if now - t < window) >= limit:
                    self.seen[addr] = times
                    return False
            times.append(now)
            self.seen[addr] = times
            if len(self.seen) > 100_000:
                self.seen = {a: t for a, t in self.seen.items() if t and now - t[-1] < longest}
            return True


# ── GitHub (optional) ────────────────────────────────────────────────────────


def open_issue(store, sig, report):
    token = os.environ.get("GITHUB_TOKEN")
    repo = os.environ.get("GITHUB_REPO", "anomal3/FreeOpenSourceSystemAI")
    if not token or report["kind"] == "hardware":
        return
    body = (
        f"Автоматически из баг-трекера FreeOS: {PUBLIC_URL}g/{sig}\n\n"
        f"Тип: {KIND_NAMES[report['kind']]}\n"
        f"Версия: {report['os'].get('version')} ({report['os'].get('arch')})\n\n"
        f"```\n{(report.get('text') or '')[:4000]}\n```\n"
    )
    request = urllib.request.Request(
        f"https://api.github.com/repos/{repo}/issues",
        data=json.dumps({"title": f"[{report['kind']}] {report['title'][:200]}", "body": body, "labels": ["bugreport"]}).encode(),
        headers={"Authorization": f"Bearer {token}", "Accept": "application/vnd.github+json", "User-Agent": "freeos-bugs"},
        method="POST",
    )
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            url = json.loads(response.read()).get("html_url")
            if url:
                store.set_issue(sig, url)
    except Exception as err:  # noqa: BLE001 - a failed issue must not lose the report
        print(f"github: issue for {sig} not opened: {err}", flush=True)


# ── HTML ─────────────────────────────────────────────────────────────────────

CSS = """
:root{color-scheme:dark}
body{margin:0;font:15px/1.45 system-ui,Segoe UI,Roboto,sans-serif;background:#0f1115;color:#e6e8ec}
header{padding:22px 32px;background:#161a21;border-bottom:1px solid #262b34}
header h1{margin:0;font-size:22px;font-weight:600}
header p{margin:6px 0 0;color:#9aa3b2;max-width:900px}
main{padding:20px 32px;max-width:1200px}
a{color:#7cb3ff;text-decoration:none}a:hover{text-decoration:underline}
nav a{margin-right:14px}
table{border-collapse:collapse;width:100%;margin-top:12px}
th,td{text-align:left;padding:7px 10px;border-bottom:1px solid #232833;vertical-align:top}
th{color:#9aa3b2;font-weight:500;font-size:13px}
.k{display:inline-block;padding:1px 8px;border-radius:10px;font-size:12px;background:#283041}
.k.panic{background:#5a1f2a}.k.crash{background:#5a3d1f}.k.hardware{background:#1f3d5a}.k.manual{background:#2f4a2a}
pre{background:#161a21;border:1px solid #262b34;padding:12px;overflow:auto;white-space:pre-wrap;word-break:break-word}
.muted{color:#8a93a3}
dl{display:grid;grid-template-columns:max-content auto;gap:4px 18px}dt{color:#9aa3b2}
"""


def esc(value):
    return html.escape("" if value is None else str(value))


def when(ts):
    return time.strftime("%Y-%m-%d %H:%M UTC", time.gmtime(ts))


def page(title, body):
    return (
        "<!doctype html><html lang=ru><head><meta charset=utf-8>"
        "<meta name=viewport content='width=device-width,initial-scale=1'>"
        f"<title>{esc(title)}</title><style>{CSS}</style></head><body>"
        "<header><h1><a href='./' style='color:inherit'>FreeOS — отчёты об ошибках</a></h1>"
        "<p>Открытый список того, что присылают машины с FreeOS, если владелец включил "
        "«Параметры → Конфиденциальность → Диагностика». В отчётах нет имён, файлов, "
        "адресов IP и MAC, серийных номеров. Если ваша система только что перезапустилась "
        "после ошибки — отчёт появится здесь сам, а описать, что вы делали, можно в "
        "«Параметры → Конфиденциальность → Отправить отчёт вручную».</p></header>"
        f"<main>{body}</main></body></html>"
    )


def render_index(store, kind, offset):
    stats = store.stats()
    links = ["<a href='./'>Все</a>"] + [
        f"<a href='./?kind={k}'>{KIND_NAMES[k]} ({stats.get(k, (0, 0))[1] or 0})</a>" for k in KINDS
    ]
    rows = []
    for g in store.groups(kind, offset):
        issue = f" · <a href='{esc(g['issue'])}'>issue</a>" if g.get("issue") else ""
        rows.append(
            f"<tr><td><span class='k {esc(g['kind'])}'>{esc(KIND_NAMES.get(g['kind'], g['kind']))}</span></td>"
            f"<td><a href='g/{esc(g['sig'])}'>{esc(g['title'])}</a>{issue}</td>"
            f"<td>{g['count']}</td><td class=muted>{when(g['last_seen'])}</td></tr>"
        )
    more = ""
    if len(rows) == PAGE:
        q = f"kind={kind}&" if kind else ""
        more = f"<p><a href='./?{q}offset={offset + PAGE}'>Дальше →</a></p>"
    table = (
        "<table><tr><th>Тип</th><th>Что случилось</th><th>Сколько раз</th><th>Последний раз</th></tr>"
        + "".join(rows)
        + "</table>"
        if rows
        else "<p class=muted>Отчётов пока нет.</p>"
    )
    return page("FreeOS — отчёты об ошибках", f"<nav>{' '.join(links)}</nav>{table}{more}")


def render_group(store, sig):
    g, reports = store.group(sig)
    if g is None:
        return None
    def dump_link(r):
        return f"<a href='../r/{r['id']}/dump'>дамп</a>" if r["dump_size"] else ""

    rows = "".join(
        f"<tr><td><a href='../r/{r['id']}'>#{r['id']}</a></td><td>{esc(r['os_version'])} {esc(r['os_arch'])}</td>"
        f"<td class=muted>{when(r['received'])}</td><td>{dump_link(r)}</td></tr>"
        for r in reports
    )
    issue = f"<p>GitHub: <a href='{esc(g['issue'])}'>{esc(g['issue'])}</a></p>" if g.get("issue") else ""
    body = (
        f"<p><a href='../'>← ко всем</a></p><h2>{esc(g['title'])}</h2>"
        f"<p><span class='k {esc(g['kind'])}'>{esc(KIND_NAMES.get(g['kind'], g['kind']))}</span> "
        f"· {g['count']} раз · впервые {when(g['first_seen'])} · последний раз {when(g['last_seen'])}</p>{issue}"
        f"<table><tr><th>Отчёт</th><th>Версия</th><th>Получен</th><th></th></tr>{rows}</table>"
    )
    return page(g["title"], body)


def render_report(store, rid):
    r = store.report(rid)
    if r is None:
        return None
    hw = ""
    if r.get("hardware"):
        try:
            hw = json.dumps(json.loads(r["hardware"]), ensure_ascii=False, indent=2)
        except json.JSONDecodeError:
            hw = r["hardware"]
    comps = ", ".join(json.loads(r["components"])) if r.get("components") else ""
    dump = f"<p><a href='{rid}/dump'>Скачать дамп ({r['dump_size']} байт)</a></p>" if r["dump_size"] else ""
    body = (
        f"<p><a href='../g/{esc(r['sig'])}'>← к группе</a></p><h2>#{rid}: {esc(r['title'])}</h2>"
        f"<dl><dt>Тип</dt><dd>{esc(KIND_NAMES.get(r['kind'], r['kind']))}</dd>"
        f"<dt>Получен</dt><dd>{when(r['received'])}</dd>"
        f"<dt>Версия</dt><dd>{esc(r['os_version'])} (сборка {esc(r['os_build'])})</dd>"
        f"<dt>Редакция</dt><dd>{esc(r['os_edition'])}</dd><dt>Архитектура</dt><dd>{esc(r['os_arch'])}</dd>"
        f"<dt>Компоненты</dt><dd>{esc(comps)}</dd></dl>{dump}"
        + (f"<h3>Подробности</h3><pre>{esc(r['text'])}</pre>" if r.get("text") else "")
        + (f"<h3>Оборудование</h3><pre>{esc(hw)}</pre>" if hw else "")
    )
    return page(f"Отчёт #{rid}", body)


# ── HTTP ─────────────────────────────────────────────────────────────────────


class Handler(BaseHTTPRequestHandler):
    server_version = "freeos-bugs/1"
    sys_version = ""

    def log_message(self, fmt, *args):  # no client addresses in the journal
        pass

    def client(self):
        return self.headers.get("X-Real-IP") or self.client_address[0]

    def send(self, status, body, ctype="text/html; charset=utf-8", extra=None):
        data = body.encode("utf-8") if isinstance(body, str) else body
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; img-src 'self'; frame-ancestors 'none'")
        self.send_header("Referrer-Policy", "no-referrer")
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def json(self, status, value):
        self.send(status, json.dumps(value, ensure_ascii=False), "application/json; charset=utf-8")

    def do_POST(self):
        path = urllib.parse.urlsplit(self.path).path
        if path not in ("/api/report", "/api/report/"):
            return self.json(404, {"error": "not found"})
        try:
            length = int(self.headers.get("Content-Length", "-1"))
        except ValueError:
            length = -1
        if length < 0:
            return self.json(411, {"error": "Content-Length required"})
        if length > MAX_BODY:
            return self.json(413, {"error": f"the report is larger than {MAX_BODY} bytes"})
        body = self.rfile.read(length)
        if not self.server.limiter.allow(self.client()):
            return self.json(429, {"error": "too many reports, try later"})
        if self.server.store.count_since(int(time.time()) - 86400) >= DAILY_CAP:
            return self.json(429, {"error": "the tracker is full for today"})
        report, err = validate(body)
        if err:
            return self.json(400, {"error": err})
        if report.pop("test"):
            print(f"test report {report['kind']}: {report['title'][:120]}", flush=True)
            return self.json(202, {"id": 0, "test": True, "url": PUBLIC_URL})
        rid, sig, new_group = self.server.store.add(report)
        print(f"report #{rid} {report['kind']} group {sig}{' (new)' if new_group else ''}: {report['title'][:120]}", flush=True)
        if new_group:
            threading.Thread(target=open_issue, args=(self.server.store, sig, report), daemon=True).start()
        self.json(201, {"id": rid, "group": sig, "url": f"{PUBLIC_URL}r/{rid}"})

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path)
        path = parts.path
        query = urllib.parse.parse_qs(parts.query)
        store = self.server.store
        if path in ("/", ""):
            kind = query.get("kind", [None])[0]
            kind = kind if kind in KINDS else None
            try:
                offset = max(0, int(query.get("offset", ["0"])[0]))
            except ValueError:
                offset = 0
            return self.send(200, render_index(store, kind, offset))
        m = re.fullmatch(r"/g/([0-9a-f]{16})", path)
        if m:
            body = render_group(store, m.group(1))
            return self.send(200, body) if body else self.send(404, page("Нет такой группы", "<p>Нет такой группы.</p>"))
        m = re.fullmatch(r"/r/(\d+)", path)
        if m:
            body = render_report(store, int(m.group(1)))
            return self.send(200, body) if body else self.send(404, page("Нет такого отчёта", "<p>Нет такого отчёта.</p>"))
        m = re.fullmatch(r"/r/(\d+)/dump", path)
        if m:
            file = os.path.join(store.dumps, f"{int(m.group(1))}.txt")
            if not os.path.isfile(file):
                return self.send(404, "no dump", "text/plain; charset=utf-8")
            with open(file, "rb") as f:
                data = f.read()
            return self.send(200, data, "text/plain; charset=utf-8",
                             {"Content-Disposition": f"attachment; filename=freeos-dump-{int(m.group(1))}.txt"})
        m = re.fullmatch(r"/api/report/(\d+)", path)
        if m:
            r = store.report(int(m.group(1)))
            if not r:
                return self.json(404, {"error": "not found"})
            for key in ("hardware", "components"):
                if r.get(key):
                    r[key] = json.loads(r[key])
            r.pop("install", None)
            return self.json(200, r)
        if path == "/api/groups":
            kind = query.get("kind", [None])[0]
            return self.json(200, store.groups(kind if kind in KINDS else None))
        if path == "/api/health":
            return self.json(200, {"ok": True})
        return self.send(404, page("Не найдено", "<p>Такой страницы нет.</p>"))


def main():
    parser = argparse.ArgumentParser(description="FreeOS bug tracker")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=5290)
    parser.add_argument("--data", default="/var/lib/freeos-bugs")
    args = parser.parse_args()
    os.makedirs(args.data, exist_ok=True)
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    server.daemon_threads = True
    server.store = Store(args.data)
    server.limiter = Limiter()
    print(f"freeos-bugs: listening on {args.host}:{args.port}, data in {args.data}, "
          f"github {'on' if os.environ.get('GITHUB_TOKEN') else 'off'}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
