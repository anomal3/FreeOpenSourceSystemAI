#!/usr/bin/env python3
# Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
# Этот файл является частью FreeOpenSourceSystemAI.
# Программа распространяется на условиях GNU General Public License v3.
"""FossAi bug tracker: an open list of the reports FossAi machines send.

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
0x7f00...)`` from a hundred machines is one group with a counter.

GitHub (optional): with ``GITHUB_TOKEN`` in the environment (from
``/etc/freeos-bugs.env``, mode 600; never in the OS image) a crash, panic or
manual report of a new group opens an issue in ``GITHUB_REPO``; later reports
of the same group become comments in that issue, at most one per group per
``COMMENT_GAP`` (the ones in between are counted in the next comment).
Hardware profiles never go to GitHub: they only count machines. Without a
token the reports stay here and the journal says so.

Demo reports: ``demo/*.json`` next to this file (the client's format plus
``"demo": true``) are shown, marked as demo, while the tracker has no real
reports; they are never stored or sent anywhere. Delete the directory or set
``FREEOS_BUGS_DEMO=off`` to drop them.
"""

import argparse
import calendar
import collections
import hashlib
import hmac
import html
import json
import os
import queue
import re
import sqlite3
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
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
PAGE = 48
# Report files (.fbr, 07.12): see parse_fbr.
MAX_UPLOAD = 256 * 1024
MAX_INFLATE = 2 * 1024 * 1024
FBR_HEAD = 16
# Per address: uploads per window; all addresses together per day.
UPLOAD_RATE = [(3600, 20), (86400, 100)]
UPLOAD_DAILY_CAP = 500
KEYS_FILE = os.environ.get("FREEOS_BUGS_KEYS", "/etc/freeos-bugs.keys")
# Drivers sent by `ddk submit` (21.12, the DDK): a .fbr of the same format,
# bigger - the sources of the driver are inside.
MAX_SUBMIT = 8 * 1024 * 1024
MAX_SUBMIT_INFLATE = 32 * 1024 * 1024
SUBMIT_RATE = [(3600, 10), (86400, 30)]
SUBMIT_DAILY_CAP = 300
E_BAD_SUBMIT = "Файл повреждён или не является присланным драйвером FossAi"
E_LICENSE = "Лицензия: каждый .c/.h драйвера должен нести SPDX-License-Identifier с GPL-2.0 (или MIT/BSD/ISC)"
E_BAD_FILE = "Файл повреждён или не является отчётом FossAi"
E_DUP_FILE = "Такой отчёт уже есть"
E_RATE_FILE = "Слишком много загрузок, повторите позже"
E_BIG_FILE = "Файл слишком большой для отчёта FossAi"
PUBLIC_URL = os.environ.get("PUBLIC_URL", "https://game.blueboxproduction.ru/bugs/")
HERE = os.path.dirname(os.path.abspath(__file__))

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
CREATE TABLE IF NOT EXISTS uploads (
    nonce TEXT PRIMARY KEY,
    at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS submissions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    received INTEGER NOT NULL,
    nonce TEXT UNIQUE NOT NULL,
    name TEXT NOT NULL,
    pci TEXT NOT NULL,
    os_version TEXT,
    files INTEGER NOT NULL,
    size INTEGER NOT NULL,
    test TEXT,
    meta TEXT NOT NULL,
    issue TEXT,
    source TEXT
);
"""
# Columns added after the first release (30.11): ALTER TABLE when missing.
MIGRATIONS = {
    # 06.12: machine id (GUID of the client), content hash, how many times the
    # same (machine, hash) came again and when last.
    "reports": [("log", "TEXT"), ("machine", "TEXT"), ("hash", "TEXT"),
                ("seen_count", "INTEGER NOT NULL DEFAULT 1"), ("seen_at", "INTEGER"),
                # 07.12: 'file' = uploaded as a .fbr file, NULL = sent by the client.
                ("source", "TEXT")],
    # issue_count: the group's count when GitHub last heard of it;
    # issue_at: when that was.
    "groups": [("issue_count", "INTEGER NOT NULL DEFAULT 0"), ("issue_at", "INTEGER NOT NULL DEFAULT 0")],
}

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

REPORT_SELECT = (
    "SELECT r.*, g.count AS group_count, g.issue AS issue FROM reports r JOIN groups g ON g.sig = r.sig"
)


class Store:
    def __init__(self, data):
        self.data = data
        self.dumps = os.path.join(data, "dumps")
        os.makedirs(self.dumps, exist_ok=True)
        self.lock = threading.Lock()
        self.db = sqlite3.connect(os.path.join(data, "bugs.db"), check_same_thread=False)
        self.db.row_factory = sqlite3.Row
        self.db.executescript(SCHEMA)
        for table, columns in MIGRATIONS.items():
            have = {row[1] for row in self.db.execute(f"PRAGMA table_info({table})")}
            for name, decl in columns:
                if name not in have:
                    self.db.execute(f"ALTER TABLE {table} ADD COLUMN {name} {decl}")
        self.db.execute("CREATE INDEX IF NOT EXISTS reports_machine_hash ON reports(machine, hash)")
        self.db.execute("PRAGMA journal_mode=WAL")
        self.db.commit()

    def add(self, report):
        now = int(time.time())
        kind = report["kind"]
        title = report["title"]
        sig = signature(kind, title)
        os_info = report.get("os") or {}
        dump = report.get("dump")
        machine = report.get("machine")
        chash = report.get("hash")
        with self.lock:
            cur = self.db.cursor()
            # The same machine and the same content: no new record, only a counter.
            if machine and chash:
                old = cur.execute("SELECT id FROM reports WHERE machine=? AND hash=? ORDER BY id LIMIT 1", (machine, chash)).fetchone()
                if old is not None:
                    cur.execute("UPDATE reports SET seen_count=seen_count+1, seen_at=? WHERE id=?", (now, old[0]))
                    self.db.commit()
                    return old[0], sig, False, True
            new_group = cur.execute("SELECT 1 FROM groups WHERE sig=?", (sig,)).fetchone() is None
            if new_group:
                cur.execute(
                    "INSERT INTO groups(sig, kind, title, first_seen, last_seen, count) VALUES(?,?,?,?,?,0)",
                    (sig, kind, title, now, now),
                )
            cur.execute("UPDATE groups SET last_seen=?, count=count+1 WHERE sig=?", (now, sig))
            cur.execute(
                "INSERT INTO reports(received, kind, sig, title, install, os_version, os_build, os_edition, os_arch,"
                " hardware, components, text, log, dump_size, machine, hash, seen_count, seen_at, source) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,1,?,?)",
                (
                    now, kind, sig, title,
                    report.get("install"),
                    os_info.get("version"), os_info.get("build"), os_info.get("edition"), os_info.get("arch"),
                    json.dumps(report.get("hardware"), ensure_ascii=False) if report.get("hardware") is not None else None,
                    json.dumps(report.get("components"), ensure_ascii=False) if report.get("components") is not None else None,
                    report.get("text"),
                    report.get("log"),
                    len(dump.encode()) if dump else 0,
                    machine, chash, now, report.get("source"),
                ),
            )
            rid = cur.lastrowid
            self.db.commit()
        if dump:
            with open(os.path.join(self.dumps, f"{rid}.txt"), "w", encoding="utf-8") as f:
                f.write(dump)
        return rid, sig, new_group, False

    def add_submission(self, nonce, meta, size, body, source):
        """A driver sent by `ddk submit`; None - this file came before."""
        now = int(time.time())
        with self.lock:
            cur = self.db.cursor()
            if cur.execute("SELECT 1 FROM submissions WHERE nonce=?", (nonce,)).fetchone():
                return None
            cur.execute(
                "INSERT INTO submissions(received, nonce, name, pci, os_version, files, size, test, meta, source) VALUES(?,?,?,?,?,?,?,?,?,?)",
                (now, nonce, meta["name"], meta["pci"], meta["os"], len(meta["sizes"]), size, test_line(meta),
                 json.dumps(meta, ensure_ascii=False), source),
            )
            sid = cur.lastrowid
            self.db.commit()
        folder = os.path.join(self.data, "submissions")
        os.makedirs(folder, exist_ok=True)
        with open(os.path.join(folder, f"{sid}.fbr"), "wb") as f:
            f.write(body)
        return sid

    def submissions(self, limit=200):
        with self.lock:
            rows = self.db.execute("SELECT id, received, name, pci, os_version, files, size, test, issue, source FROM submissions ORDER BY id DESC LIMIT ?", (limit,)).fetchall()
        return [dict(r) for r in rows]

    def submission(self, sid):
        with self.lock:
            row = self.db.execute("SELECT * FROM submissions WHERE id=?", (sid,)).fetchone()
        if row is None:
            return None
        out = dict(row)
        out["meta"] = load_json(out["meta"]) or {}
        return out

    def submission_file(self, sid):
        try:
            with open(os.path.join(self.data, "submissions", f"{int(sid)}.fbr"), "rb") as f:
                return f.read()
        except OSError:
            return None

    def set_submission_meta(self, sid, meta):
        with self.lock:
            self.db.execute("UPDATE submissions SET meta=? WHERE id=?", (json.dumps(meta, ensure_ascii=False), sid))
            self.db.commit()

    def set_submission_issue(self, sid, url):
        with self.lock:
            self.db.execute("UPDATE submissions SET issue=? WHERE id=?", (url, sid))
            self.db.commit()

    def nonce_seen(self, nonce):
        with self.lock:
            return self.db.execute("SELECT 1 FROM uploads WHERE nonce=?", (nonce,)).fetchone() is not None

    def nonce_add(self, nonce):
        with self.lock:
            self.db.execute("INSERT OR IGNORE INTO uploads(nonce, at) VALUES(?,?)", (nonce, int(time.time())))
            self.db.commit()

    def last_received(self):
        with self.lock:
            return self.db.execute("SELECT COALESCE(MAX(received),0) FROM reports").fetchone()[0]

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
            return dict(g) if g else None

    def reports(self, kind=None, sig=None, offset=0, limit=PAGE):
        where, args = [], []
        if kind:
            where.append("r.kind=?")
            args.append(kind)
        if sig:
            where.append("r.sig=?")
            args.append(sig)
        sql = REPORT_SELECT + (" WHERE " + " AND ".join(where) if where else "") + " ORDER BY r.id DESC LIMIT ? OFFSET ?"
        with self.lock:
            return [dict(r) for r in self.db.execute(sql, (*args, limit, offset)).fetchall()]

    def report(self, rid):
        with self.lock:
            r = self.db.execute(REPORT_SELECT + " WHERE r.id=?", (rid,)).fetchone()
            return dict(r) if r else None

    def dump(self, rid):
        file = os.path.join(self.dumps, f"{int(rid)}.txt")
        if not os.path.isfile(file):
            return None
        with open(file, encoding="utf-8", errors="replace") as f:
            return f.read()

    def kind_counts(self):
        with self.lock:
            return dict(self.db.execute("SELECT kind, COUNT(*) FROM reports GROUP BY kind").fetchall())

    def machines(self):
        """Machines that shared statistics: distinct anonymous install ids, plus
        hardware profiles that came without one (an old client)."""
        with self.lock:
            by_machine = self.db.execute("SELECT COUNT(DISTINCT machine) FROM reports WHERE machine IS NOT NULL").fetchone()[0]
            # Old clients (0.9.1168/9) have no machine id: their install ids, then
            # their hardware profiles without either.
            with_id = self.db.execute(
                "SELECT COUNT(DISTINCT install) FROM reports WHERE machine IS NULL AND install IS NOT NULL").fetchone()[0]
            without = self.db.execute(
                "SELECT COUNT(*) FROM reports WHERE machine IS NULL AND install IS NULL AND kind='hardware'").fetchone()[0]
            return by_machine + with_id + without

    def hardware_latest(self, limit=3000):
        """The newest report with a hardware profile of every machine (its `machine`
        id, else its install id, else the report itself): [(id, hardware dict)]."""
        with self.lock:
            rows = self.db.execute(
                "SELECT id, machine, install, hardware FROM reports WHERE hardware IS NOT NULL ORDER BY id DESC LIMIT ?",
                (limit,)).fetchall()
        seen, out = set(), []
        for row in rows:
            key = row["machine"] or ("i" + row["install"] if row["install"] else f"r{row['id']}")
            hw = load_json(row["hardware"])
            if key in seen or not isinstance(hw, dict) or not (hw.get("pci") or hw.get("input")):
                continue
            seen.add(key)
            out.append((row["id"], hw))
        return out

    # GitHub bookkeeping.
    def set_issue(self, sig, url, count, at):
        with self.lock:
            self.db.execute("UPDATE groups SET issue=?, issue_count=?, issue_at=? WHERE sig=?", (url, count, at, sig))
            self.db.commit()

    def mark_commented(self, sig, count, at):
        with self.lock:
            self.db.execute("UPDATE groups SET issue_count=?, issue_at=? WHERE sig=?", (count, at, sig))
            self.db.commit()

    def groups_to_comment(self, before):
        """Groups with an issue, new reports since GitHub last heard, and the
        last comment older than ``before``."""
        with self.lock:
            rows = self.db.execute(
                "SELECT * FROM groups WHERE issue IS NOT NULL AND count>issue_count AND issue_at<=? ORDER BY last_seen",
                (before,),
            ).fetchall()
            return [dict(r) for r in rows]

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
    return validate_obj(data)


def validate_obj(data):
    """The report as stored (from a parsed JSON object), or an error text."""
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
    machine = clip(data.get("machine"), 64)
    if machine and not re.fullmatch(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}", machine):
        machine = None
    chash = clip(data.get("hash"), 64)
    if chash and not re.fullmatch(r"[0-9a-fA-F]{32}", chash):
        chash = None
    components = data.get("components")
    if not isinstance(components, list):
        components = None
    else:
        components = [clip(scrub(str(c)), 64) for c in components[:64]]
    dump = data.get("dump")
    if dump is not None and not isinstance(dump, str):
        dump = None
    log = data.get("log")
    if log is not None and not isinstance(log, str):
        log = None
    return {
        "kind": kind,
        "title": title,
        "os": os_info,
        "install": install,
        "machine": machine.lower() if machine else None,
        "hash": chash.lower() if chash else None,
        "hardware": scrub_tree(data.get("hardware")) if data.get("hardware") is not None else None,
        "components": components,
        "text": scrub(clip(data.get("text"), MAX_TEXT)),
        "log": scrub(clip(log, MAX_TEXT)) if log else None,
        "dump": scrub(dump) if dump else None,
        # `bugreport ping` (the QEMU scenario): checked like any report, answered, not kept.
        "test": data.get("test") is True,
    }, None


# ── Report files (.fbr) ──────────────────────────────────────────────────────
#
# `FBR1` | version u8 (1) | flags u8 (bit 0: zlib, required) | key id u16 LE |
# inflated length u32 LE | packed length u32 LE | zlib stream | HMAC-SHA256 (32)
# over everything before it. The inflated JSON is the client's report plus
# `nonce` (32 hex) and `created` (unix time). The key of each id is in
# KEYS_FILE (`<id>:<64 hex>` per line), made by `cargo xtask` into
# build/keys/report-hmac.hex; every image of that build carries it, so the tag
# keeps out edited and hand-made files, not someone who takes the key from an
# image. Keys are only added, so old versions keep working.


def load_keys(path=None):
    keys = {}
    try:
        with open(path or KEYS_FILE, encoding="ascii") as f:
            for line in f:
                line = line.strip()
                if not line or line.startswith("#") or ":" not in line:
                    continue
                kid, hexkey = line.split(":", 1)
                try:
                    keys[int(kid)] = bytes.fromhex(hexkey.strip())
                except ValueError:
                    continue
    except OSError:
        pass
    return {k: v for k, v in keys.items() if len(v) >= 16}


def parse_fbr(body, keys, max_body=MAX_UPLOAD, max_inflate=MAX_INFLATE):
    """The JSON object inside a report file, or None for any defect (the
    caller says one thing: the file is damaged)."""
    if len(body) < FBR_HEAD + 32 or len(body) > max_body or body[:4] != b"FBR1":
        return None
    version, flags = body[4], body[5]
    if version != 1 or not flags & 1 or flags & ~1:
        return None
    key_id = int.from_bytes(body[6:8], "little")
    raw = int.from_bytes(body[8:12], "little")
    packed = int.from_bytes(body[12:16], "little")
    if len(body) != FBR_HEAD + packed + 32 or raw == 0 or raw > max_inflate:
        return None
    key = keys.get(key_id)
    if key is None:
        return None
    want = hmac.new(key, body[:-32], hashlib.sha256).digest()
    if not hmac.compare_digest(want, body[-32:]):
        return None
    # The tag is good, so the file is ours; the cap still protects against a bomb.
    z = zlib.decompressobj()
    try:
        data = z.decompress(body[FBR_HEAD:-32], max_inflate + 1)
    except zlib.error:
        return None
    if len(data) != raw or z.unconsumed_tail or not z.eof:
        return None
    try:
        obj = json.loads(data.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError):
        return None
    return obj if isinstance(obj, dict) else None


def schema_filter(obj):
    """Only the known fields with the expected types; the rest is dropped.
    None when a required field is missing or has a wrong type."""
    nonce, created = obj.get("nonce"), obj.get("created")
    if not (isinstance(nonce, str) and re.fullmatch(r"[0-9a-f]{32}", nonce)):
        return None
    if not (isinstance(created, int) and not isinstance(created, bool) and 1_700_000_000 <= created <= time.time() + 86400):
        return None
    out = {}
    for key, limit in (("kind", 16), ("title", MAX_TITLE * 2), ("install", 64), ("machine", 64), ("hash", 64)):
        v = obj.get(key)
        if v is not None:
            if not isinstance(v, str) or len(v) > limit:
                return None
            out[key] = v
    for key in ("text", "log", "dump"):
        v = obj.get(key)
        if v is not None:
            if not isinstance(v, str) or len(v) > MAX_INFLATE:
                return None
            out[key] = v
    os_info = obj.get("os")
    if os_info is not None:
        if not isinstance(os_info, dict):
            return None
        out["os"] = {k: os_info[k] for k in ("version", "build", "edition", "arch") if isinstance(os_info.get(k), str) and len(os_info[k]) <= 64}
    if obj.get("hardware") is not None:
        if not isinstance(obj["hardware"], dict) or len(json.dumps(obj["hardware"])) > 512 * 1024:
            return None
        out["hardware"] = obj["hardware"]
    if obj.get("components") is not None:
        c = obj["components"]
        if not isinstance(c, list) or len(c) > 256 or not all(isinstance(i, str) and len(i) <= 128 for i in c):
            return None
        out["components"] = c
    return nonce, out


def validate_file(body, keys):
    """(nonce, report) for a good .fbr file, else (None, None)."""
    obj = parse_fbr(body, keys)
    if obj is None:
        return None, None
    got = schema_filter(obj)
    if got is None:
        return None, None
    nonce, filtered = got
    report, err = validate_obj(filtered)
    # A client report always carries both; without them dedup would not work.
    if err or not report["machine"] or not report["hash"]:
        return None, None
    report["test"] = False
    report["source"] = "file"
    return nonce, report


# ── Drivers sent by people (21.12, the DDK) ──────────────────────────────────
#
# `ddk submit` on a FossAi machine: the sources of a driver of Linux (or one
# written from a DDK template) that was built, run and tested there, the
# module lines, the PCI ids, the device census (ids, classes, drivers only),
# the logs of `ddk run`/`ddk test`, the FossAi version and the licence of
# every file. The same .fbr container as a report file; the client checks the
# licence, and so does this server. `cargo xtask ddk-import <id>` takes it into
# the tree (it downloads /api/driver-submissions/<id>/file).

GPL2_IDS = ("GPL-2.0", "GPL-2.0-only", "GPL-2.0-or-later", "GPL-2.0+")
PERMISSIVE_IDS = ("MIT", "BSD-2-Clause", "BSD-3-Clause", "ISC", "BSD-3-Clause-Clear", "X11", "Zlib")
SPDX = re.compile(r"SPDX-License-Identifier:\s*(.+)")


def license_ok(expression):
    """GPL-2.0 in any form, or only licences GPL-2.0 takes in (the same rule
    as `ddk submit` and `xtask ddk-import`)."""
    expression = expression.strip().removesuffix("*/").strip()
    ids = [w for w in re.split(r"[\s()]+", expression) if w and w not in ("OR", "AND", "WITH", "or", "and")
           and not w.endswith("-note") and not w.endswith("-exception")]
    return bool(ids) and (any(i in GPL2_IDS for i in ids) or all(i in PERMISSIVE_IDS for i in ids))


def file_license(data):
    head = data[:2048].decode("utf-8", "replace").splitlines()[:12]
    for line in head:
        m = SPDX.search(line)
        if m:
            return m.group(1).strip().removesuffix("*/").strip()
    return None


def cargo_license(data):
    """`license = "..."` of the [package] of a Cargo.toml."""
    package = False
    for line in data.decode("utf-8", "replace").splitlines():
        line = line.strip()
        if line.startswith("["):
            package = line == "[package]"
        elif package:
            m = re.match(r'license\s*=\s*"([^"]{1,100})"', line)
            if m:
                return m.group(1)
    return None


def shown_licenses(files):
    """What the page of a driver says about each source."""
    out = {f: file_license(d) for f, d in files.items() if f.endswith((".c", ".h", ".rs"))}
    if "Cargo.toml" in files:
        out["Cargo.toml"] = cargo_license(files["Cargo.toml"])
    return out


def validate_submission(obj):
    """(nonce, meta, files) or (None, error). `files` is {path: bytes}."""
    import base64
    if obj.get("kind") != "driver-submission":
        return None, E_BAD_SUBMIT
    nonce = obj.get("nonce")
    if not (isinstance(nonce, str) and re.fullmatch(r"[0-9a-f]{32}", nonce)):
        return None, E_BAD_SUBMIT
    name = obj.get("name")
    if not (isinstance(name, str) and re.fullmatch(r"[a-z][a-z0-9_]{0,23}", name)):
        return None, E_BAD_SUBMIT
    pci = obj.get("pci")
    if not (isinstance(pci, str) and re.fullmatch(r"[0-9a-f]{4}:[0-9a-f]{4}( [0-9a-f]{4}:[0-9a-f]{4}){0,15}", pci)):
        return None, E_BAD_SUBMIT
    raw = obj.get("files")
    if not isinstance(raw, dict) or not raw or len(raw) > 2000:
        return None, E_BAD_SUBMIT
    files, bad = {}, []
    for path, text in raw.items():
        if not isinstance(path, str) or not isinstance(text, str) or ".." in path or path.startswith("/") or "\\" in path or len(path) > 300:
            return None, E_BAD_SUBMIT
        try:
            data = base64.b64decode(text, validate=True)
        except ValueError:
            return None, E_BAD_SUBMIT
        if path.endswith((".c", ".h")):
            lic = file_license(data)
            if lic is None or not license_ok(lic):
                bad.append(f"{path}: {lic or 'нет SPDX'}")
        files[path] = data
    if bad:
        return None, E_LICENSE + ": " + "; ".join(bad[:10])
    text = lambda key, limit: (obj.get(key) if isinstance(obj.get(key), str) else "")[:limit]
    os_info = obj.get("os") if isinstance(obj.get("os"), dict) else {}
    meta = {
        "name": name, "pci": pci,
        "claims": text("claims", 2000),
        "modules": text("modules", 4000),
        "config": text("config", 8000),
        "driver_kind": text("driver_kind", 16),
        "wifi": obj.get("wifi") is True,
        "os": str(os_info.get("version", ""))[:120],
        "ddk": text("ddk", 16), "linux": text("linux", 32),
        "census": scrub(text("census", 64 * 1024)),
        "test": scrub(text("test", MAX_TEXT)),
        "run_log": scrub(text("run_log", MAX_TEXT)),
        "lang": "rust" if obj.get("lang") == "rust" else "c",
        "notes": scrub(files.get("NOTES.md", b"")[:64 * 1024].decode("utf-8", "replace")),
        "licenses": shown_licenses(files),
        "sizes": {f: len(d) for f, d in files.items()},
    }
    return (nonce, meta, files), None


def test_line(meta):
    for line in (meta.get("test") or "").splitlines():
        if line.startswith("ddk test: ") and " passed" in line:
            return line[len("ddk test: "):]
    return "—"


# ── Demo reports ─────────────────────────────────────────────────────────────


class Demo:
    """``demo/*.json``: one example per kind, shown while nothing real came."""

    def __init__(self, folder):
        self.rows = []
        if os.environ.get("FREEOS_BUGS_DEMO", "on").lower() in ("off", "0", "no") or not os.path.isdir(folder):
            return
        for name in sorted(os.listdir(folder)):
            if not name.endswith(".json"):
                continue
            stem = re.sub(r"[^a-z0-9-]", "", name[:-5].lower())
            try:
                with open(os.path.join(folder, name), "rb") as f:
                    raw = f.read()
                report, err = validate(raw)
                received = json.loads(raw).get("received")
            except (OSError, ValueError) as err_:
                print(f"demo: {name} skipped: {err_}", flush=True)
                continue
            if err:
                print(f"demo: {name} skipped: {err}", flush=True)
                continue
            try:
                ts = calendar.timegm(time.strptime(received, "%Y-%m-%d %H:%M")) if received else 0
            except (TypeError, ValueError):
                ts = 0
            dump = report.get("dump")
            self.rows.append({
                "id": f"demo-{stem}",
                "received": ts or int(time.time()),
                "kind": report["kind"],
                "sig": signature(report["kind"], report["title"]),
                "title": report["title"],
                "install": None,
                "os_version": report["os"].get("version"),
                "os_build": report["os"].get("build"),
                "os_edition": report["os"].get("edition"),
                "os_arch": report["os"].get("arch"),
                "hardware": json.dumps(report["hardware"], ensure_ascii=False) if report.get("hardware") is not None else None,
                "components": json.dumps(report["components"], ensure_ascii=False) if report.get("components") is not None else None,
                "text": report.get("text"),
                "log": report.get("log"),
                "dump_size": len(dump.encode()) if dump else 0,
                "dump_text": dump,
                "group_count": 1,
                "issue": None,
                "demo": True,
            })
        order = {k: i for i, k in enumerate(("panic", "crash", "manual", "hardware"))}
        self.rows.sort(key=lambda r: order.get(r["kind"], 9))

    def get(self, rid):
        return next((r for r in self.rows if r["id"] == rid), None)

    def list(self, kind=None):
        return [r for r in self.rows if not kind or r["kind"] == kind]


# ── Rate limit (memory only) ─────────────────────────────────────────────────


class Limiter:
    def __init__(self, rate=None):
        self.lock = threading.Lock()
        self.seen = {}
        self.rate = rate

    def allow(self, addr):
        now = time.time()
        rate = self.rate if self.rate is not None else RATE
        longest = max(w for w, _ in rate)
        with self.lock:
            times = [t for t in self.seen.get(addr, []) if now - t < longest]
            for window, limit in rate:
                if sum(1 for t in times if now - t < window) >= limit:
                    self.seen[addr] = times
                    return False
            times.append(now)
            self.seen[addr] = times
            if len(self.seen) > 100_000:
                self.seen = {a: t for a, t in self.seen.items() if t and now - t[-1] < longest}
            return True


# ── Hardware summaries ───────────────────────────────────────────────────────

PCI_VENDORS = {
    "8086": "Intel", "10de": "NVIDIA", "1002": "AMD", "1022": "AMD", "10ec": "Realtek", "14e4": "Broadcom",
    "168c": "Qualcomm Atheros", "1969": "Qualcomm Atheros", "17cb": "Qualcomm", "144d": "Samsung",
    "1987": "Phison", "15b7": "Sandisk/WD", "c0a9": "Micron/Crucial", "1c5c": "SK hynix", "1e0f": "KIOXIA",
    "126f": "Silicon Motion", "1b4b": "Marvell", "1b21": "ASMedia", "1106": "VIA", "1912": "Renesas",
    "1033": "NEC", "104c": "Texas Instruments", "1217": "O2 Micro", "10b5": "PLX", "1af4": "Red Hat virtio",
    "1b36": "Red Hat QEMU", "1234": "QEMU/Bochs", "15ad": "VMware", "80ee": "VirtualBox", "1414": "Microsoft Hyper-V",
    "1d6a": "Aquantia", "1fc9": "Tehuti", "13b5": "ARM", "1ae0": "Google", "106b": "Apple", "1c00": "WCH", "2646": "Kingston", "1cc1": "ADATA", "1d97": "Shenzhen Longsys",
}


def load_json(text):
    if not text:
        return None
    try:
        return json.loads(text)
    except (TypeError, ValueError):
        return None


def vendor_name(pci_id):
    return PCI_VENDORS.get(str(pci_id or "").split(":")[0].lower(), "")


# ── Devices without a driver, names, origin of drivers (11.12) ───────────────
#
# A report of a client of 11.12 or newer carries, per PCI function, the human
# `name` (the client's table, crates/devnames), the `subsystem`, the `class_code`
# and the driver's `origin`; an older report has only vendor:device, the class
# words and the driver name. Both are read here: what the client did not say the
# tracker works out itself - from `pci.ids` when the server has one (hwdata),
# else from the vendor table above and the class.

# Where a driver's code comes from, by the name the kernel prints. A mirror of
# crates/devnames/src/origin.rs (ORIGINS): `native` is written here, `linux-port`
# is re-typed from a Linux driver, `linux-layer` is Linux code running on top.
ORIGINS = {
    "e1000e": "linux-port", "igb": "linux-port", "igc": "linux-port", "alx": "linux-port",
    "atl1c": "linux-port", "tg3": "linux-port", "sky2": "linux-port", "atlantic": "linux-port",
    "rtl8169": "linux-port", "rtl8101": "linux-port", "rtl8168": "linux-port", "rtl8125": "linux-port",
    "rtl8126": "linux-port", "rtl8127": "linux-port",
    "ath12k": "linux-port", "ath9k": "linux-port", "iwlwifi": "linux-port",
    "e1000": "native", "ahci": "native", "nvme": "native", "xhci": "native", "ehci": "native", "ohci": "native",
    "hda": "native", "bochs vbe": "native", "vmsvga": "native", "virtio-blk": "native", "virtio-net": "native",
    "virtio-gpu": "native", "virtio-input": "native", "virtio-snd": "native", "intel display": "native",
    "nvidia (read-only)": "native", "amdgpu (read-only)": "native", "i8042 keyboard": "native",
    "i8042 mouse": "native", "usb hid": "native", "kernel": "native",
}
ORIGIN_TITLES = {
    "native": "своё", "linux-port": "перенос из Linux", "linux-layer": "через слой Linux", "unknown": "не определено",
}
ORIGIN_CSS = {"native": "ok", "linux-port": "warn", "linux-layer": "warn"}
STATE_TITLES = {
    "active": "работает", "idle": "драйвер есть, не занят этим устройством", "none": "нет драйвера",
    "firmware": "драйвер встроен, нет прошивки", "not-needed": "драйвер не нужен",
    "failed": "драйвер есть, но устройство не запустил",
}

# The census words of the kernel (an old report has only these) and the class
# codes (a new one) as a kind of device in Russian.
KIND_BY_WORDS = {
    "ethernet controller": "Ethernet", "network controller": "Wi-Fi или сетевой адаптер",
    "vga display": "видеокарта", "display controller": "видеокарта", "multimedia controller": "звук/мультимедиа",
    "memory controller": "служебный блок памяти (PMC/P2SB)", "communication controller": "контроллер связи (MEI/UART)",
    "system peripheral": "системное устройство (кардридер, DMA, таймер)", "input controller": "устройство ввода",
    "smbus controller": "SMBus", "serial bus controller": "последовательная шина (SPI/I2C/Type-C)",
    "sata controller (ahci)": "контроллер SATA", "sata controller": "контроллер SATA", "nvme controller": "контроллер NVMe",
    "storage controller": "контроллер хранилища", "scsi storage controller": "контроллер SCSI/SAS",
    "ide controller": "контроллер IDE", "usb controller (xhci)": "контроллер USB 3", "usb controller (ehci)": "контроллер USB 2",
    "usb controller (ohci)": "контроллер USB", "usb controller (uhci)": "контроллер USB", "usb controller": "контроллер USB",
    "host bridge": "хост-мост", "isa bridge": "мост ISA/LPC", "pci bridge": "мост PCI", "bridge": "мост",
    "unclassified device": "устройство без класса", "other device": "прочее устройство",
}
KIND_BY_CODE = {
    (0x01, 0x06): "контроллер SATA", (0x01, 0x08): "контроллер NVMe", (0x01, 0x04): "RAID", (0x02, 0x00): "Ethernet",
    (0x02, 0x80): "Wi-Fi", (0x03, None): "видеокарта", (0x04, 0x03): "звук (HD Audio, в том числе по HDMI/DP)",
    (0x04, 0x01): "аудио", (0x05, None): "служебный блок памяти (PMC/P2SB)", (0x07, 0x80): "контроллер связи (MEI/UART)",
    (0x08, 0x05): "кардридер (SD)", (0x0C, 0x03): "контроллер USB", (0x0C, 0x05): "SMBus",
    (0x0C, 0x80): "последовательная шина (SPI/I2C/Type-C)", (0x0D, None): "беспроводной контроллер",
    (0x11, 0x80): "датчики/термоконтроллер", (0xFF, None): "нестандартное устройство",
}

PCI_IDS_FILES = (os.environ.get("PCI_IDS", ""), "/usr/share/hwdata/pci.ids", "/usr/share/misc/pci.ids", "/usr/share/pci.ids")
_pci_ids_cache = {}


def pci_ids(files=None):
    """`pci.ids` as {vendor: (name, {device: name})}; empty when the server has none.
    Read once per process (the file is a few hundred KiB)."""
    key = tuple(files) if files is not None else PCI_IDS_FILES
    if key in _pci_ids_cache:
        return _pci_ids_cache[key]
    vendors = {}
    for path in key:
        if not path or not os.path.isfile(path):
            continue
        try:
            with open(path, encoding="utf-8", errors="replace") as f:
                current = None
                for line in f:
                    if not line.strip() or line.startswith("#"):
                        continue
                    if line.startswith("C "):  # the class list follows the devices
                        break
                    if line[0] != "\t":
                        vid, _, name = line.rstrip("\n").partition("  ")
                        current = vid.strip().lower()
                        vendors[current] = (name.strip(), {})
                    elif line.startswith("\t\t") or current is None:
                        continue  # subsystems
                    else:
                        did, _, name = line.strip().partition("  ")
                        vendors[current][1][did.lower()] = name.strip()
        except OSError:
            continue
        if vendors:
            break
    _pci_ids_cache[key] = vendors
    return vendors


def class_tuple(dev):
    """(class, subclass) from `class_code` (`cc:ss:pp`), or None."""
    m = re.fullmatch(r"([0-9a-fA-F]{2}):([0-9a-fA-F]{2})(?::[0-9a-fA-F]{2})?", str(dev.get("class_code") or ""))
    return (int(m.group(1), 16), int(m.group(2), 16)) if m else None


def device_kind(dev):
    """What kind of device it is, in Russian."""
    given = dev.get("device_kind")
    if isinstance(given, str) and given:
        return given
    code = class_tuple(dev)
    if code:
        kind = KIND_BY_CODE.get(code) or KIND_BY_CODE.get((code[0], None))
        if kind:
            return kind
    return KIND_BY_WORDS.get(str(dev.get("class") or ""), str(dev.get("class") or "устройство"))


# What the name of a device says about its kind, for the classes that say little
# (an old report has only "other device", "system peripheral" ...).
GENERIC_CLASSES = {"other device", "system peripheral", "memory controller", "serial bus controller",
                   "communication controller", "unclassified device", "network controller", "input controller"}
KIND_HINTS = (
    ("card reader", "кардридер"), ("sd host", "кардридер"), ("mmc", "кардридер"), ("cardbus", "CardBus"),
    ("wireless", "Wi-Fi"), ("wifi", "Wi-Fi"), ("wi-fi", "Wi-Fi"), ("wlan", "Wi-Fi"), ("802.11", "Wi-Fi"),
    ("thermal", "термодатчик"), ("i2c", "I2C"), ("spi controller", "SPI (флэш прошивки)"),
    ("uart", "UART"), ("management engine", "Management Engine"), ("mei", "Management Engine"),
    ("hd audio", "звук"), ("high definition audio", "звук"), ("audio", "звук"), ("smbus", "SMBus"),
    ("sensor hub", "датчики (ISH)"), ("p2sb", "служебный блок чипсета"), ("pmc", "управление питанием (PMC)"),
    ("gaussian", "ускоритель ИИ (GMM)"), ("bluetooth", "Bluetooth"), ("ethernet", "Ethernet"), ("thunderbolt", "Thunderbolt"),
)
VENDOR_NOISE = (" Corporation", ", Inc.", " Inc.", " Co., Ltd.", " Co.,Ltd.", " Semiconductor", " Technologies", " Technology")


def short_vendor(name):
    for noise in VENDOR_NOISE:
        name = name.replace(noise, "")
    return name.strip(" ,")


def describe_device(dev, files=None):
    """(model_or_vendor, kind, exact): the person's name of a PCI function, its
    kind in Russian, and whether the model is known (not only vendor and kind).
    The client's own table (the `model` it sends) wins; then `pci.ids`; then the
    vendor table."""
    vid, _, did = str(dev.get("id") or "").lower().partition(":")
    kind = device_kind(dev)
    if dev.get("model"):
        return str(dev["model"]), kind, True
    vendor, devices = pci_ids(files).get(vid, ("", {}))
    model = devices.get(did)
    if model:
        if str(dev.get("class") or "") in GENERIC_CLASSES and not dev.get("device_kind"):
            low = model.lower()
            kind = next((k for needle, k in KIND_HINTS if needle in low), kind)
        return f"{short_vendor(vendor)} {model}".strip(), kind, True
    if dev.get("name"):
        return str(dev["name"]).split(" — ")[0], kind, False
    vendor = PCI_VENDORS.get(vid) or short_vendor(vendor)
    return vendor or "устройство", kind, False


def device_name(dev, files=None):
    """(`name — kind`, exact), as one line."""
    name, kind, exact = describe_device(dev, files)
    return (f"{name} — {kind}" if kind and kind not in name else name), exact


def driver_origin(dev):
    """native / linux-port / linux-layer / unknown for a device that has a driver;
    '' for one that has none."""
    driver = str(dev.get("driver") or "-")
    if driver in ("", "-"):
        return ""
    given = dev.get("origin")
    if given in ORIGIN_TITLES:
        return given
    return ORIGINS.get(driver, "unknown")


def pci_functions(hw):
    return [d for d in (hw.get("pci") or []) if isinstance(d, dict)] if isinstance(hw, dict) else []


def input_devices(hw):
    return [d for d in (hw.get("input") or []) if isinstance(d, dict)] if isinstance(hw, dict) else []


def lacks_driver(dev):
    """A PCI function that needs a driver and has none (bridges and what the
    kernel marks `not-needed` are not it). A built-in driver that waits for its
    firmware counts: the device does not work."""
    if dev.get("state") not in ("none", "firmware"):
        return False
    return "bridge" not in str(dev.get("class") or "") and (class_tuple(dev) or (0, 0))[0] != 0x06


def no_driver_list(hw):
    """The devices without a driver, as dicts for the page: PCI functions, then
    the input devices the kernel found but cannot drive."""
    out = []
    for d in pci_functions(hw):
        if lacks_driver(d):
            name, kind, exact = describe_device(d)
            out.append({"name": name, "exact": exact, "kind": kind, "id": d.get("id") or "",
                        "subsystem": d.get("subsystem") or "", "where": d.get("address") or "",
                        "state": d.get("state"), "driver": d.get("driver") or "-", "bus": "pci"})
    for d in input_devices(hw):
        if d.get("state") == "none":
            out.append({"name": str(d.get("what") or "устройство ввода"), "exact": True, "kind": "ввод",
                        "id": d.get("id") or "", "subsystem": "", "where": d.get("place") or "",
                        "state": "none", "driver": "-", "bus": "input", "note": d.get("note") or ""})
    return out


def partial_list(hw):
    """Devices that work, but not with a driver of their own (a touchpad that the
    kernel only drives as an ordinary mouse)."""
    return [{"name": str(d.get("what") or ""), "id": d.get("id") or "", "where": d.get("place") or "", "note": d.get("note") or ""}
            for d in input_devices(hw) if d.get("state") == "idle" and d.get("note")]


def origin_summary(hw):
    """{origin: sorted driver names} for the drivers that serve something on this
    machine (state `active`): PCI functions, USB controllers, PS/2 and the rest."""
    found = {}
    for d in pci_functions(hw) + input_devices(hw) + [u for u in (hw.get("usb") or []) if isinstance(u, dict)]:
        if d.get("state", "active") != "active":
            continue
        origin = driver_origin(d)
        if origin:
            found.setdefault(origin, set()).add(str(d.get("driver")))
    return {k: sorted(v) for k, v in found.items()}


def linux_count(hw):
    """How many drivers at work here are not ours: ported or through the Linux layer."""
    summary = origin_summary(hw)
    return len(summary.get("linux-port", [])) + len(summary.get("linux-layer", []))


def size_gib(mib):
    try:
        mib = int(mib)
    except (TypeError, ValueError):
        return ""
    if mib <= 0:
        return ""
    gib = mib / 1024
    return (f"{gib:.0f}" if gib >= 10 else f"{gib:.1f}".replace(".", ",")) + " ГБ"


def known(value):
    return value if value and str(value).strip().lower() not in ("unknown", "-", "none", "default string", "to be filled by o.e.m.") else ""


def hw_brief(hw):
    """CPU, GPU, RAM and board as short lines (empty strings when unknown)."""
    if not isinstance(hw, dict):
        return {}
    cpu = hw.get("cpu") if isinstance(hw.get("cpu"), dict) else {}
    cpu_line = known(cpu.get("model")) or known(cpu.get("smbios"))
    if cpu_line and cpu.get("count"):
        cpu_line += f" · {cpu['count']} потоков"
    gpus = []
    for dev in hw.get("pci") or []:
        if not isinstance(dev, dict):
            continue
        if "display" in str(dev.get("class", "")) or "vga" in str(dev.get("class", "")):
            line = " ".join(x for x in (vendor_name(dev.get("id")), str(dev.get("id") or "")) if x)
            if known(dev.get("driver")):
                line += f" · {dev['driver']}"
            gpus.append(line)
    if not gpus and known(hw.get("display_driver")):
        gpus.append(str(hw["display_driver"]))

    def two(obj):
        if not isinstance(obj, dict):
            return ""
        return " ".join(x for x in (known(obj.get("vendor")), known(obj.get("product"))) if x)

    board = two(hw.get("board")) or two(hw.get("system"))
    ram = size_gib(hw.get("memory_mib"))
    modules = [m for m in hw.get("memory_modules") or [] if isinstance(m, str)]
    if ram and modules:
        ram += f" · {len(modules)} мод."
    return {"cpu": cpu_line, "gpu": "; ".join(gpus), "ram": ram, "board": board}


def os_line(r):
    parts = []
    version = r.get("os_version")
    if version:
        parts.append(f"FossAi {version}")
    if r.get("os_build") and r.get("os_build") not in str(version or "").split(".")[-1:]:
        parts.append(f"сборка {r['os_build']}")
    parts += [x for x in (r.get("os_arch"), r.get("os_edition")) if x]
    return " · ".join(parts)


def panic_fields(text):
    out = {}
    for line in (text or "").splitlines():
        key, sep, value = line.partition(":")
        if sep and key.strip() in ("reason", "location", "code", "version", "uptime") and key.strip() not in out:
            out[key.strip()] = value.strip()
    return out


def split_dump(dump):
    """A panic dump is a header, then ``---- kernel log ...``."""
    if not dump:
        return "", ""
    head, sep, log = dump.partition("---- kernel log")
    if not sep:
        return dump, ""
    return head.rstrip(), log.split("\n", 1)[1] if "\n" in log else ""


def cause_line(r):
    """The second line of a card: where it happened / what the person wrote."""
    kind = r.get("kind")
    if kind == "panic":
        f = panic_fields(r.get("text"))
        return " · ".join(x for x in (f.get("location"), f.get("code")) if x)
    if kind in ("crash", "manual"):
        first = next((line.strip() for line in (r.get("text") or "").splitlines() if line.strip()), "")
        if kind == "crash":
            # `  linux       : D2R.exe crashed: ...`: the journal's source column goes.
            first = re.sub(r"^[a-z][\w-]*\s*:\s+", "", first)
        return first[:220]
    return ""


def card_title(r, hw):
    if r.get("kind") == "hardware":
        sys = hw.get("system") if isinstance(hw, dict) and isinstance(hw.get("system"), dict) else {}
        name = " ".join(x for x in (known(sys.get("vendor")), known(sys.get("product"))) if x)
        return name or hw_brief(hw).get("board") or "Профиль оборудования"
    if r.get("kind") == "manual":
        return re.sub(r"^manual:\s*", "", r.get("title") or "") or KIND_NAMES["manual"]
    if r.get("kind") == "panic":
        reason = panic_fields(r.get("text")).get("reason")
        if reason:
            return reason
    return r.get("title") or KIND_NAMES.get(r.get("kind"), "")


# ── GitHub ───────────────────────────────────────────────────────────────────

GITHUB_API = os.environ.get("GITHUB_API", "https://api.github.com")
ISSUE_KINDS = ("crash", "panic", "manual")
ISSUE_LIMITS = [(3600, 10), (86400, 40)]
COMMENT_LIMITS = [(3600, 30), (86400, 200)]
# One comment per group per hour; repeats in between go into the next one.
COMMENT_GAP = 3600
# How often waiting repeats are looked at without a new report.
SWEEP = 600


def fence(text, limit):
    text = (text or "").strip()
    if len(text) > limit:
        text = text[:limit] + "\n… (обрезано)"
    return "````text\n" + text.replace("````", "` ` ` `") + "\n````\n"


class GitHub:
    """Issues for crash/panic/manual groups; repeats as comments; one worker
    thread so two reports of one group never open two issues."""

    def __init__(self, store, token=None, repo=None, api=None):
        self.store = store
        self.token = (os.environ.get("GITHUB_TOKEN", "") if token is None else token).strip()
        # A GitHub App (04.12): issues are signed by `<app>[bot]` instead of a
        # person. App id, installation id and the private key file; the
        # short-lived installation token is fetched and renewed here. A plain
        # GITHUB_TOKEN is only the fallback while the app is not configured.
        self.app = None
        app_id = os.environ.get("GH_APP_ID", "").strip()
        inst = os.environ.get("GH_APP_INSTALLATION_ID", "").strip()
        key_file = os.environ.get("GH_APP_KEY_FILE", "").strip()
        if token is None and app_id and inst and key_file:
            self.app = {"id": app_id, "installation": inst, "key": key_file, "token": "", "until": 0.0}
        self.repo = repo or os.environ.get("GITHUB_REPO", "anomal3/FreeOpenSourceSystemAI")
        self.api = (api or GITHUB_API).rstrip("/")
        self.queue = queue.Queue(maxsize=1000)
        self.spent = {"issue": collections.deque(), "comment": collections.deque()}
        self.pause_until = 0.0
        self.warned = False
        if self.enabled:
            threading.Thread(target=self.run, daemon=True, name="github").start()

    @property
    def enabled(self):
        return bool(self.token or self.app)

    def bearer(self):
        """The token to send: the app's installation token (renewed a few
        minutes before it ends) or the plain one."""
        app = self.app
        if app is None:
            return self.token
        now = time.time()
        if app["token"] and now < app["until"] - 300:
            return app["token"]
        try:
            import jwt  # PyJWT with cryptography: RS256
            with open(app["key"], "rb") as handle:
                key = handle.read()
            assertion = jwt.encode({"iat": int(now) - 30, "exp": int(now) + 540, "iss": app["id"]}, key, algorithm="RS256")
            if isinstance(assertion, bytes):
                assertion = assertion.decode()
            request = urllib.request.Request(
                f"{self.api}/app/installations/{app['installation']}/access_tokens",
                data=b"{}",
                headers={
                    "Authorization": f"Bearer {assertion}",
                    "Accept": "application/vnd.github+json",
                    "X-GitHub-Api-Version": "2022-11-28",
                    "User-Agent": "freeos-bugs",
                },
                method="POST",
            )
            with urllib.request.urlopen(request, timeout=20) as response:
                answer = json.loads(response.read() or b"{}")
            app["token"] = answer.get("token", "")
            # expires_at is an hour ahead; keep it simple and renew every 50 min.
            app["until"] = now + 3000
            if app["token"]:
                return app["token"]
        except Exception as err:  # noqa: BLE001 - fall back, never lose a report
            print(f"github: app token: {err!r}", flush=True)
        return self.token

    # Called by the HTTP handler for every stored report.
    def submit(self, rid, kind):
        if kind not in ISSUE_KINDS:
            return
        if not self.enabled:
            print(f"github: off (no GITHUB_TOKEN / GitHub App in /etc/freeos-bugs.env), report #{rid} stays only in the tracker", flush=True)
            return
        try:
            self.queue.put_nowait(rid)
        except queue.Full:
            print(f"github: queue full, report #{rid} not forwarded", flush=True)

    def run(self):
        while True:
            try:
                rid = self.queue.get(timeout=SWEEP)
            except queue.Empty:
                rid = None
            try:
                if rid is not None:
                    self.handle(rid)
                self.sweep()
            except Exception as err:  # noqa: BLE001 - the worker must live on
                print(f"github: {err!r}", flush=True)

    def budget(self, what):
        now = time.time()
        if now < self.pause_until:
            return False
        limits = ISSUE_LIMITS if what == "issue" else COMMENT_LIMITS
        spent = self.spent[what]
        longest = max(w for w, _ in limits)
        while spent and now - spent[0] >= longest:
            spent.popleft()
        return all(sum(1 for t in spent if now - t < window) < limit for window, limit in limits)

    def handle(self, rid):
        r = self.store.report(rid)
        if not r or r["kind"] not in ISSUE_KINDS:
            return
        g = self.store.group(r["sig"])
        if g is None or g.get("issue"):
            return  # a repeat: sweep() comments when the group's gap has passed
        if not self.budget("issue"):
            print(f"github: issue limit reached, group {g['sig']} waits for its next report", flush=True)
            return
        answer = self.call("POST", "/issues", {
            "title": f"[{r['kind']}] {g['title'][:200]}",
            "body": self.issue_body(g, r),
            "labels": ["bugreport", r["kind"]],
        })
        url = answer.get("html_url") if answer else None
        if url:
            self.spent["issue"].append(time.time())
            self.store.set_issue(g["sig"], url, g["count"], int(time.time()))
            print(f"github: group {g['sig']} -> {url}", flush=True)

    def sweep(self):
        now = int(time.time())
        for g in self.store.groups_to_comment(now - COMMENT_GAP):
            if g["kind"] not in ISSUE_KINDS:
                continue
            m = re.search(r"/issues/(\d+)", g["issue"] or "")
            if not m:
                continue
            if not self.budget("comment"):
                print("github: comment limit reached, repeats wait", flush=True)
                return
            latest = self.store.reports(sig=g["sig"], limit=1)
            if not latest:
                continue
            answer = self.call("POST", f"/issues/{m.group(1)}/comments", {"body": self.comment_body(g, latest[0])})
            if answer is not None:
                self.spent["comment"].append(time.time())
                self.store.mark_commented(g["sig"], g["count"], now)
                print(f"github: group {g['sig']} +{g['count'] - g['issue_count']} -> comment on #{m.group(1)}", flush=True)

    def call(self, method, path, payload, retry=True):
        request = urllib.request.Request(
            f"{self.api}/repos/{self.repo}{path}",
            data=json.dumps(payload, ensure_ascii=False).encode(),
            headers={
                "Authorization": f"Bearer {self.bearer()}",
                "Accept": "application/vnd.github+json",
                "X-GitHub-Api-Version": "2022-11-28",
                "Content-Type": "application/json",
                "User-Agent": "freeos-bugs",
            },
            method=method,
        )
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                return json.loads(response.read() or b"{}")
        except urllib.error.HTTPError as err:
            detail = err.read()[:300].decode("utf-8", "replace")
            if err.code == 422 and retry and "labels" in payload:
                # A token that may not create labels: open the issue without them.
                return self.call(method, path, {k: v for k, v in payload.items() if k != "labels"}, retry=False)
            if err.code in (403, 429):
                try:
                    wait = int(err.headers.get("Retry-After") or 900)
                except ValueError:
                    wait = 900
                self.pause_until = time.time() + wait
                print(f"github: {err.code}, paused for {wait} s: {detail}", flush=True)
            else:
                print(f"github: {method} {path}: HTTP {err.code}: {detail}", flush=True)
        except Exception as err:  # noqa: BLE001 - a failed call must not lose the report
            print(f"github: {method} {path}: {err}", flush=True)
        return None

    def driver_submitted(self, sid):
        """An issue for a driver sent by `ddk submit` (21.12): what came, the
        test, how to take it in. In a thread of its own - the answer to the
        machine does not wait for GitHub."""
        if not self.enabled:
            print(f"github: off, driver submission #{sid} stays only in the tracker", flush=True)
            return
        threading.Thread(target=self._driver_issue, args=(sid,), daemon=True, name="github-driver").start()

    def _driver_issue(self, sid):
        sub = self.store.submission(sid)
        if not sub or sub.get("issue") or not self.budget("issue"):
            return
        meta = sub["meta"]
        body = (
            f"**Присланный драйвер** из FossAi (`ddk submit`): [{PUBLIC_URL}driver-submissions/{sid}]({PUBLIC_URL}driver-submissions/{sid})\n\n"
            "| | |\n|---|---|\n"
            f"| Драйвер | `{meta.get('name')}` |\n| Карты | `{meta.get('pci')}` |\n| Таблица драйвера | `{meta.get('claims', '')[:200]}` |\n"
            f"| FossAi | {meta.get('os', '')} |\n| Linux | {meta.get('linux', '')} |\n| Файлов | {len(meta.get('sizes', {}))} |\n"
            f"| ddk test | {test_line(meta)} |\n\n"
            "### Модули\n" + fence(meta.get("modules"), 4000)
            + "\n### ddk test\n" + fence("\n".join((meta.get("test") or "").splitlines()[:40]), 8000)
            + f"\n### Принять\n```\ncargo xtask ddk-import {sid}\n```\n"
            "Проверяет подпись и лицензию, раскладывает исходники в `tools/ldhost/linux`, шимы в `tools/ldhost/contrib/`, строки в `MODULES.contrib`.\n"
            "\n---\n_Создано автоматически баг-трекером FossAi._\n"
        )
        answer = self.call("POST", "/issues", {
            "title": f"[driver] {meta.get('name')} ({meta.get('pci')})",
            "body": body[:60000],
            "labels": ["driver-submission"],
        })
        url = answer.get("html_url") if answer else None
        if url:
            self.spent["issue"].append(time.time())
            self.store.set_submission_issue(sid, url)
            print(f"github: driver submission #{sid} -> {url}", flush=True)

    @staticmethod
    def facts(r):
        hw = hw_brief(load_json(r.get("hardware")))
        rows = [("Версия", os_line(r)), ("ЦП", hw.get("cpu")), ("Видео", hw.get("gpu")), ("ОЗУ", hw.get("ram")), ("Плата", hw.get("board"))]
        return "\n".join(f"| {k} | {str(v).replace('|', '/')} |" for k, v in rows if v)

    def issue_body(self, g, r):
        body = (
            f"**{KIND_NAMES[r['kind']]}** из баг-трекера FreeOS: группа [{g['sig']}]({PUBLIC_URL}g/{g['sig']}), "
            f"отчёт [#{r['id']}]({PUBLIC_URL}r/{r['id']})"
            + (f", уже {g['count']} раз" if g["count"] > 1 else "")
            + "\n\n| | |\n|---|---|\n" + self.facts(r) + "\n\n### Что случилось\n" + fence(r.get("text"), 6000)
        )
        if r["kind"] == "panic":
            dump = self.store.dump(r["id"]) or ""
            head, log = split_dump(dump)
            if log:
                tail = "\n".join(log.rstrip().splitlines()[-80:])
                body += "\n### Журнал ядра (последние строки)\n" + fence(tail, 20000)
            body += f"\nПолный дамп: {PUBLIC_URL}r/{r['id']}/dump\n"
        elif r.get("log"):
            body += "\n### Журнал\n" + fence("\n".join(r["log"].rstrip().splitlines()[-80:]), 20000)
        body += "\n---\n_Создано автоматически баг-трекером FreeOS. Повторы этой ошибки приходят сюда комментариями._\n"
        return body[:60000]

    def comment_body(self, g, r):
        new = g["count"] - g["issue_count"]
        return (
            f"Повторилась ещё {new} раз (всего {g['count']}). Последний отчёт: [#{r['id']}]({PUBLIC_URL}r/{r['id']})\n\n"
            "| | |\n|---|---|\n" + self.facts(r) + "\n\n" + fence(r.get("text"), 2000)
        )[:60000]


# ── HTML ─────────────────────────────────────────────────────────────────────

CSS = """
:root{color-scheme:dark;--bg:#0f172a;--panel:#131c2f;--card:#162036;--line:#263247;--line2:#1e2a3f;--muted:#94a3b8;--soft:#a8b5c8;--text:#f1f5f9;
--link:#7db4ff;--acc:#3b82f6;--acc2:#2563eb;--ok:#4ade80;--err:#ef4444;--warn:#e0b24a;--r:10px;--r2:12px;--s1:8px;--s2:16px;--s3:24px;--s4:32px;
--font:Inter,system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
*{box-sizing:border-box}
html{-webkit-text-size-adjust:100%}
body{margin:0;font:15px/1.5 var(--font);background:var(--bg);color:var(--text)}
a{color:var(--link);text-decoration:none}a:hover{text-decoration:underline}
:focus-visible{outline:2px solid #93c5fd;outline-offset:2px;border-radius:6px}
.skip{position:absolute;left:var(--s2);top:-64px;background:var(--acc2);color:#fff;padding:var(--s1) var(--s2);border-radius:var(--r);z-index:10}
.skip:focus{top:var(--s1);text-decoration:none}
.site{background:var(--panel);border-bottom:1px solid var(--line)}
.bar{max-width:1360px;margin:0 auto;padding:0 var(--s4);min-height:56px;display:flex;align-items:center;justify-content:space-between;gap:var(--s2)}
.brand{display:flex;align-items:center;gap:12px;color:var(--text);min-height:44px;white-space:nowrap}
.brand:hover{text-decoration:none}
.brand svg{flex:none;display:block}
.brand b{font-size:17px;font-weight:600;letter-spacing:.2px}
.brand span{color:var(--muted);padding-left:12px;border-left:1px solid var(--line)}
.links{display:flex;gap:4px;overflow-x:auto;scrollbar-width:none}
.links::-webkit-scrollbar{display:none}
.links a{display:inline-flex;align-items:center;min-height:44px;padding:0 12px;border-radius:var(--r);color:var(--soft);white-space:nowrap;transition:background .15s,color .15s}
.links a:hover{background:#1b2740;color:var(--text);text-decoration:none}
main{padding:var(--s3) var(--s4) 40px;max-width:1360px;margin:0 auto}
.hero{display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:var(--s2) var(--s4);background:var(--panel);border:1px solid var(--line);border-radius:var(--r2);padding:var(--s3);margin:0 0 var(--s2);transition:border-color .15s,background .15s}
.hero.drag{border-color:var(--acc);background:#14213b}
.hero .txt{flex:1 1 480px;min-width:0}
.hero h1{margin:0 0 var(--s1);font-size:26px;line-height:1.25;font-weight:600;letter-spacing:-.2px}
.hero p{margin:0;color:var(--soft);max-width:760px}
.hero details{margin-top:var(--s1);color:var(--soft);max-width:760px}
.hero details summary{display:inline-block;cursor:pointer;color:var(--link);min-height:28px}
.hero details p{margin:var(--s1) 0 0}
.cta{display:flex;flex-direction:column;align-items:flex-start;gap:var(--s1);flex:0 0 auto}
.btn{display:inline-flex;align-items:center;justify-content:center;gap:var(--s1);min-height:44px;padding:0 20px;border-radius:var(--r);border:1px solid var(--acc);background:var(--acc2);color:#fff;font:inherit;font-weight:600;cursor:pointer;transition:background .15s,transform .15s}
.btn:hover{background:var(--acc)}.btn:active{transform:translateY(1px)}
.btn[disabled]{opacity:.6;cursor:default}
.btn svg{flex:none}
.hint{color:var(--muted);font-size:13px}
#up{display:none;margin:0 0 var(--s2);padding:12px var(--s2);border-radius:var(--r);border:1px solid var(--line);background:var(--card)}
#up.on{display:block}
#up.ok{border-color:#1f6b3b;color:var(--ok)}#up.err{border-color:#7f1d1d;color:#fca5a5}#up.info{border-color:#3a4a66;color:var(--text)}
#up .bar2{height:4px;background:var(--line);border-radius:2px;margin-top:var(--s1);overflow:hidden}
#up .bar2 i{display:block;height:100%;width:0;background:var(--acc);transition:width .2s}
.tiles{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:var(--s2);margin:0 0 var(--s3)}
.tile{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:var(--s2);min-width:0}
.tile b{display:block;font-size:28px;line-height:1.2;font-weight:600;font-variant-numeric:tabular-nums;overflow-wrap:anywhere}
.tile span{display:block;color:var(--muted);font-size:13px;margin-top:4px}
.stat{display:none}
nav.tabs{display:flex;flex-wrap:wrap;gap:var(--s1);margin:0 0 var(--s2);border-bottom:1px solid var(--line);padding-bottom:12px}
nav.tabs a{display:inline-flex;align-items:center;min-height:36px;padding:0 12px;border-radius:var(--r);color:var(--soft);background:var(--panel);border:1px solid var(--line);transition:background .15s}
nav.tabs a:hover{background:#1b2740;text-decoration:none}
nav.tabs a.on{background:#1e2f52;border-color:#2f4a7d;color:var(--text)}
nav.tabs a span{color:var(--muted);margin-left:6px;font-variant-numeric:tabular-nums}
.note{background:#162036;border:1px solid #2d3a55;border-radius:var(--r);padding:12px var(--s2);margin:0 0 var(--s2);color:#c9d4ea}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(340px,1fr));gap:var(--s2)}
.card{background:var(--card);border:1px solid var(--line);border-left:4px solid #3a4355;border-radius:var(--r);padding:14px var(--s2);display:flex;flex-direction:column;gap:var(--s1);min-width:0}
.card.panic{border-left-color:#d0485e}.card.crash{border-left-color:#e08a3c}.card.hardware{border-left-color:var(--acc)}.card.manual{border-left-color:#5cb85c}
.card .top{display:flex;flex-wrap:wrap;gap:6px;align-items:center;font-size:13px;color:var(--muted)}
.card .top time{margin-left:auto}
.card h3{margin:0;font-size:16px;font-weight:600;line-height:1.3;overflow-wrap:anywhere}
.card h3 a{color:var(--text)}
.card .cause{margin:0;font:13px/1.4 ui-monospace,Consolas,monospace;color:#d9c7a3;overflow-wrap:anywhere}
.card dl{margin:0;display:grid;grid-template-columns:max-content minmax(0,1fr);gap:2px 10px;font-size:13px}
.card dt{color:var(--muted)}.card dd{margin:0;overflow-wrap:anywhere}
.card footer{margin-top:auto;display:flex;flex-wrap:wrap;gap:6px 14px;align-items:center;font-size:13px;color:var(--muted);padding-top:6px;border-top:1px solid var(--line2)}
.card footer .more{margin-left:auto}
.b{display:inline-block;padding:1px 9px;border-radius:10px;font-size:12px;background:#283041;color:var(--text);white-space:nowrap}
.b.panic{background:#5a1f2a}.b.crash{background:#5a3d1f}.b.hardware{background:#1f3d5a}.b.manual{background:#2f4a2a}
.b.demo{background:#5b4a12;color:#ffe39a}.b.file{background:#27324a;color:#c7d6f2}
.empty{color:var(--muted);padding:30px 0}
.back{margin:0 0 10px}
h2.t{margin:4px 0 6px;font-size:22px;overflow-wrap:anywhere}
.meta{color:var(--soft);display:flex;flex-wrap:wrap;gap:6px 14px;align-items:center;margin-bottom:18px}
section{background:var(--card);border:1px solid var(--line);border-radius:var(--r);padding:14px 18px;margin:0 0 14px}
section h3{margin:0 0 10px;font-size:16px}
section h4{margin:14px 0 6px;font-size:14px;color:var(--soft);font-weight:500}
section dl{margin:0;display:grid;grid-template-columns:max-content minmax(0,1fr);gap:4px 18px}
section dt{color:var(--soft)}section dd{margin:0;overflow-wrap:anywhere}
.chips span{display:inline-block;background:#202b44;border-radius:6px;padding:0 8px;margin:0 4px 4px 0;font-size:13px}
.chips code{font-size:12px}
.ids{display:flex;flex-wrap:wrap;gap:4px}.ids span{margin:0;line-height:22px}
.drv h1{overflow-wrap:anywhere}.drv .txt p{margin-top:12px}.drv .btn:hover{text-decoration:none}
.checks{list-style:none;margin:0;padding:0;display:grid;gap:6px}
.checks li{display:flex;gap:10px;color:var(--text);overflow-wrap:anywhere}.checks span{flex:none}
.checks .ok span{color:var(--ok)}.checks .warn span{color:var(--warn)}
section.fold{padding:0}.fold summary{display:flex;align-items:center;gap:10px;margin:0;padding:12px 18px;min-height:44px;color:var(--text)}
.fold summary::before{content:"";flex:none;width:7px;height:7px;border:solid var(--muted);border-width:0 2px 2px 0;transform:rotate(-45deg);transition:transform .15s}
.fold details[open]>summary::before{transform:rotate(45deg)}
.fold summary::-webkit-details-marker{display:none}.fold summary .muted{font-size:13px}
.fold pre,.fold .tw{margin:0 18px 16px}.fold pre{max-height:520px}
.tw{overflow-x:auto}
table{border-collapse:collapse;width:100%;font-size:13px;font-variant-numeric:tabular-nums}
th,td{text-align:left;padding:6px 10px;border-bottom:1px solid var(--line2);vertical-align:top;white-space:nowrap}
td.w{white-space:normal}
th{color:var(--soft);font-weight:500}
code,pre{font:13px/1.45 ui-monospace,Consolas,monospace}
pre{background:#0b1222;border:1px solid var(--line);border-radius:8px;padding:10px 12px;margin:6px 0;overflow:auto;white-space:pre-wrap;word-break:break-word}
details summary{cursor:pointer;color:var(--link);margin:4px 0}
.quote{white-space:pre-wrap;background:#0b1222;border-left:3px solid #5cb85c;padding:10px 14px;border-radius:6px}
.ok{color:var(--ok)}.warn{color:var(--warn)}.muted{color:var(--muted)}
.pager{margin:18px 0}
.tools{display:flex;flex-wrap:wrap;gap:10px 16px;align-items:center;margin:0 0 var(--s2)}
.tools input{flex:1 1 280px;max-width:520px;min-height:40px;padding:8px 12px;border-radius:var(--r);border:1px solid var(--line);background:#0b1222;color:var(--text);font:inherit}
.tools input:focus{outline:2px solid #3a5a8c;border-color:#3a5a8c}
.views{display:flex;gap:4px}
.views button{min-height:40px;padding:0 14px;border-radius:var(--r);border:1px solid var(--line);background:var(--panel);color:var(--soft);font:inherit;cursor:pointer;transition:background .15s}
.views button:hover{background:#1b2740}
.views button.on{background:#1e2f52;color:var(--text);border-color:#2f4a7d}
.found{color:var(--soft);font-size:13px;font-variant-numeric:tabular-nums}.found b{color:var(--text)}
.sum{display:none;color:var(--soft);font-size:13px;overflow-wrap:anywhere}
#view[data-view=table] .grid{display:none}
#view:not([data-view=table]) .tbl{display:none}
#view[data-view=list] .grid{grid-template-columns:1fr;gap:6px}
#view[data-view=list] .card{flex-direction:row;flex-wrap:wrap;align-items:center;gap:4px 14px;padding:8px 14px}
#view[data-view=list] .card dl,#view[data-view=list] .card .cause,#view[data-view=list] .card footer{display:none}
#view[data-view=list] .card .top{order:0}#view[data-view=list] .card h3{order:1;font-size:15px}
#view[data-view=list] .card .sum{display:block;order:2;flex:1 1 300px}
.hide{display:none!important}
tr.row:hover td{background:#1a2640}
@media (max-width:900px){.bar,main{padding-left:var(--s2);padding-right:var(--s2)}}
@media (max-width:640px){.bar{flex-wrap:wrap;padding-top:4px;padding-bottom:4px}.brand span{display:none}.links{width:100%}
main{padding-top:var(--s2)}.hero{padding:var(--s2)}.hero h1{font-size:22px}.cta,.cta .btn{width:100%}
.tiles{grid-template-columns:repeat(2,minmax(0,1fr));gap:var(--s1)}.tile:last-child{grid-column:1/-1}.tile b{font-size:24px}
.grid{grid-template-columns:1fr}.card .top time{margin-left:0;width:100%}
nav.tabs a,.views button,.tools input{min-height:44px}
section{padding:12px}section dl{grid-template-columns:1fr}section dt{margin-top:6px}}
@media (pointer:coarse){nav.tabs a,.views button,.tools input{min-height:44px}}
@media (prefers-reduced-motion:reduce){*{transition:none!important;animation:none!important;scroll-behavior:auto!important}}
"""


JS = r"""
(function(){
var p=function(n){return n<10?'0'+n:''+n};
function fmt(ts){var d=new Date(ts*1000),o=-d.getTimezoneOffset(),sg=o<0?'-':'+';o=Math.abs(o);
var h=Math.floor(o/60),m=o%60;
return d.getFullYear()+'-'+p(d.getMonth()+1)+'-'+p(d.getDate())+' '+p(d.getHours())+':'+p(d.getMinutes())+' GMT'+sg+h+(m?':'+p(m):'');}
var ts=document.querySelectorAll('time[data-ts]');
for(var i=0;i<ts.length;i++){var v=fmt(+ts[i].getAttribute('data-ts'));
if(ts[i].hasAttribute('data-d'))v=v.split(' ')[0];else if(ts[i].hasAttribute('data-t'))v=v.split(' ').slice(1).join(' ');
ts[i].textContent=v;}
(function(){
var box=document.getElementById('up'),file=document.getElementById('file'),btn=document.getElementById('attach'),hero=document.getElementById('hero');
if(!box||!file||!btn)return;
var MAX=8*1024*1024;
function show(cls,text,pct){box.className='on '+cls;box.textContent='';var t=document.createElement('div');t.textContent=text;box.appendChild(t);
if(pct!==undefined){var b=document.createElement('div');b.className='bar2';var i=document.createElement('i');i.style.width=pct+'%';b.appendChild(i);box.appendChild(b);}}
function send(f){
if(!f)return;
if(!/\.fbr$/i.test(f.name)||f.size<48||f.size>MAX){show('err','Файл повреждён или не является отчётом FossAi');return;}
btn.disabled=true;show('info','Загрузка «'+f.name+'»…',0);
var x=new XMLHttpRequest();x.open('POST','/bugs/api/upload');x.setRequestHeader('Content-Type','application/octet-stream');
x.upload.onprogress=function(e){if(e.lengthComputable)show('info','Загрузка «'+f.name+'»…',Math.round(100*e.loaded/e.total));};
x.onerror=function(){btn.disabled=false;show('err','Нет связи с сервером, попробуйте позже');};
x.onload=function(){btn.disabled=false;var j={};try{j=JSON.parse(x.responseText)}catch(e){}
if(x.status===201&&j.kind==='driver-submission'){show('ok','Драйвер принят, спасибо');setTimeout(function(){location.href=j.url||'/bugs/driver-submissions';},1500);}
else if(x.status===201){show('ok','Отчёт принят, спасибо');setTimeout(function(){if(location.pathname==='/bugs/')location.reload();else location.href='/bugs/';},1500);}
else if(x.status===409||j.duplicate){show('info',j.error||'Такой отчёт уже есть');}
else{show('err',j.error||('Ошибка сервера '+x.status));}};
x.send(f);}
btn.onclick=function(){file.value='';file.click();};
file.onchange=function(){send(file.files&&file.files[0]);};
if(hero){var n=0;
hero.addEventListener('dragenter',function(e){e.preventDefault();n++;hero.classList.add('drag');});
hero.addEventListener('dragover',function(e){e.preventDefault();});
hero.addEventListener('dragleave',function(){n=Math.max(0,n-1);if(!n)hero.classList.remove('drag');});
hero.addEventListener('drop',function(e){e.preventDefault();n=0;hero.classList.remove('drag');var f=e.dataTransfer&&e.dataTransfer.files&&e.dataTransfer.files[0];send(f);});}
})();
var view=document.getElementById('view');if(!view)return;
var store={get:function(k){try{return localStorage.getItem(k)}catch(e){return null}},set:function(k,v){try{localStorage.setItem(k,v)}catch(e){}}};
var btns=document.querySelectorAll('.views button');
function setView(v){if(v!=='cards'&&v!=='list'&&v!=='table')v='cards';view.setAttribute('data-view',v);
for(var i=0;i<btns.length;i++){btns[i].className=btns[i].getAttribute('data-v')===v?'on':'';}store.set('bugs.view',v);}
for(var i=0;i<btns.length;i++){btns[i].onclick=function(){setView(this.getAttribute('data-v'));};}
setView(store.get('bugs.view')||'cards');
var q=document.getElementById('q'),items=view.querySelectorAll('[data-s]');
function filter(){var words=q.value.toLowerCase().split(/\s+/).filter(Boolean),shown=0,seen={},cards=0;
for(var i=0;i<items.length;i++){var s=items[i].getAttribute('data-s'),ok=true;
for(var j=0;j<words.length;j++){if(s.indexOf(words[j])<0){ok=false;break;}}
if(ok)items[i].classList.remove('hide');else items[i].classList.add('hide');
if(items[i].tagName==='ARTICLE'){cards++;if(ok){shown++;var m=items[i].getAttribute('data-m');seen[m||('x'+i)]=1;}}}
document.getElementById('found').textContent=shown;
document.getElementById('fm').textContent=Object.keys(seen).length;
document.getElementById('none').className=(shown||!cards)?'empty hide':'empty';
store.set('bugs.q',q.value);}
q.oninput=filter;q.value=store.get('bugs.q')||'';filter();
})();
"""


def esc(value):
    return html.escape("" if value is None else str(value))


def when(ts):
    return time.strftime("%Y-%m-%d %H:%M GMT+0", time.gmtime(ts))


def tm(ts):
    """A time as an element: the browser rewrites it to its own zone as
    ``2026-12-03 22:01 GMT+3``; without a script it reads ``GMT+0`` (= UTC)."""
    return f"<time data-ts='{int(ts)}'>{time.strftime('%Y-%m-%d %H:%M', time.gmtime(ts))} GMT+0</time>"


def plural(n, one, few, many):
    n = abs(int(n))
    if n % 10 == 1 and n % 100 != 11:
        return one
    if 2 <= n % 10 <= 4 and not 12 <= n % 100 <= 14:
        return few
    return many


REPO = "https://github.com/anomal3/FreeOpenSourceSystemAI"
LOGO = ("<svg width=28 height=28 viewBox='0 0 28 28' aria-hidden=true focusable=false><rect width=28 height=28 rx=7 fill='#3b82f6'/>"
        "<path d='M9.5 8h9M9.5 8v12M9.5 14h6.5' fill=none stroke='#fff' stroke-width=2.4 stroke-linecap=round stroke-linejoin=round /></svg>")
UPLOAD_ICON = ("<svg width=18 height=18 viewBox='0 0 24 24' aria-hidden=true focusable=false fill=none stroke=currentColor stroke-width=2 "
               "stroke-linecap=round stroke-linejoin=round><path d='M12 16V4M7 9l5-5 5 5M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3'/></svg>")


def page(title, body, hero=""):
    return (
        "<!doctype html><html lang=ru><head><meta charset=utf-8>"
        "<meta name=viewport content='width=device-width,initial-scale=1'>"
        "<meta name=color-scheme content=dark><meta name=theme-color content='#0f172a'>"
        f"<title>{esc(title)}</title><style>{CSS}</style></head><body>"
        "<a class=skip href='#main'>К содержимому</a>"
        "<header class=site><div class=bar>"
        f"<a class=brand href='/bugs/' aria-label='FossAi, отчёты об ошибках: на главную'>{LOGO}<b>FossAi</b><span>Отчёты об ошибках</span></a>"
        "<nav class=links aria-label='Ссылки проекта'>"
        "<a href='/bugs/drivers'>Драйверы</a>"
        "<a href='/bugs/driver-submissions'>Присланные драйверы</a>"
        f"<a href='{REPO}' rel='noopener noreferrer'>GitHub</a>"
        f"<a href='{REPO}/blob/HEAD/ROADMAP.md' rel='noopener noreferrer'>Roadmap</a>"
        f"<a href='{REPO}/releases' rel='noopener noreferrer'>Скачать</a></nav></div></header>"
        f"<main id=main>{hero}{body}</main><script src='/bugs/app.js'></script></body></html>"
    )


FILE_BADGE = "<span class='b file'>загружен файлом</span>"


def kind_badge(kind):
    return f"<span class='b {esc(kind)}'>{esc(KIND_NAMES.get(kind, kind))}</span>"


def search_text(r, hw, brief):
    """What the page's search box looks in: title, system, CPU, video, board, machine."""
    parts = [card_title(r, hw), KIND_NAMES.get(r.get("kind"), ""), os_line(r), brief.get("cpu"), brief.get("gpu"),
             brief.get("ram"), brief.get("board"), r.get("machine")]
    # Also the devices that have no driver: "RTS525A" finds the machines that need it.
    parts += [f"{d['name']} {d['id']}" for d in no_driver_list(hw)]
    return " ".join(str(p) for p in parts if p).lower()


def machine_key(r):
    return r.get("machine") or (("i" + r["install"]) if r.get("install") else "")


def render_row(r, base):
    hw = load_json(r.get("hardware"))
    brief = hw_brief(hw)
    link = f"{base}r/{esc(r['id'])}"
    seen = (r.get("seen_count") or 1)
    cells = [tm(r["received"]), kind_badge(r["kind"]), f"<a href='{link}'>{esc(card_title(r, hw))}</a>", esc(os_line(r)),
             esc(brief.get("cpu")), esc(brief.get("gpu")), f"<code>{esc((r.get('machine') or '')[:8])}</code>", esc(seen if seen > 1 else "")]
    return (f"<tr class=row data-s='{esc(search_text(r, hw, brief))}' data-m='{esc(machine_key(r))}'>"
            + "".join(f"<td>{c}</td>" for c in cells) + "</tr>")


def render_card(r, base):
    hw = load_json(r.get("hardware"))
    brief = hw_brief(hw)
    link = f"{base}r/{esc(r['id'])}"
    demo = "<span class='b demo'>Демо-пример</span>" if r.get("demo") else ""
    cause = cause_line(r)
    rows = [("ОС", os_line(r)), ("ЦП", brief.get("cpu")), ("Видео", brief.get("gpu")), ("ОЗУ", brief.get("ram"))]
    if r.get("machine"):
        again = (r.get("seen_count") or 1) - 1
        rows.append(("Машина", r["machine"][:8] + (f" · повторов: {again}" if again > 0 else "")))
    if r.get("kind") != "hardware" or card_title(r, hw) != brief.get("board"):
        rows.append(("Плата", brief.get("board")))
    missing = no_driver_list(hw)
    if missing:
        names = ", ".join(d["name"].split(" — ")[0] for d in missing[:2]) + ("…" if len(missing) > 2 else "")
        rows.append(("Без драйвера", f"{len(missing)}: {names}"))
    dl = "".join(f"<dt>{k}</dt><dd>{esc(v)}</dd>" for k, v in rows if v)
    foot = []
    if not r.get("demo") and r.get("group_count", 1) > 1:
        foot.append(f"<a href='{base}g/{esc(r['sig'])}'>{r['group_count']} {plural(r['group_count'], 'раз', 'раза', 'раз')} в группе</a>")
    if r.get("issue"):
        num = re.search(r"/issues/(\d+)", r["issue"])
        foot.append(f"<a href='{esc(r['issue'])}'>GitHub #{num.group(1) if num else ''}</a>")
    if r.get("dump_size"):
        foot.append(f"дамп {r['dump_size'] // 1024 or 1} КБ")
    foot.append(f"<a class=more href='{link}'>Подробнее →</a>")
    return (
        f"<article class='card {esc(r['kind'])}' data-s='{esc(search_text(r, hw, brief))}' data-m='{esc(machine_key(r))}'>"
        f"<div class=top>{kind_badge(r['kind'])}{demo}{FILE_BADGE if r.get('source') == 'file' else ''}{tm(r['received'])}</div>"
        f"<h3><a href='{link}'>{esc(card_title(r, hw))}</a></h3>"
        + f"<span class=sum>{esc(' · '.join(x for x in (os_line(r), brief.get('cpu'), brief.get('gpu')) if x))}</span>"
        + (f"<p class=cause>{esc(cause)}</p>" if cause and cause != card_title(r, hw) else "")
        + (f"<dl>{dl}</dl>" if dl else "")
        + f"<footer>{' · '.join(foot[:-1])}{foot[-1]}</footer></article>"
    )


def render_index(store, demo, kind, offset):
    counts = store.kind_counts()
    total = sum(counts.values())
    showing_demo = total == 0 and bool(demo.rows)
    tab_counts = {k: len(demo.list(k)) for k in KINDS} if showing_demo else counts
    tabs = [f"<a class='{'on' if not kind else ''}' href='./'>Все<span>{sum(tab_counts.values())}</span></a>"] + [
        f"<a class='{'on' if kind == k else ''}' href='./?kind={k}'>{KIND_NAMES[k]}<span>{tab_counts.get(k, 0)}</span></a>"
        for k in KINDS
    ]
    machines = store.machines()
    last = store.last_received()
    last_tile = (f"<b><time data-ts='{last}' data-d>{time.strftime('%Y-%m-%d', time.gmtime(last))}</time></b>"
                 f"<span>последний отчёт · <time data-ts='{last}' data-t>{time.strftime('%H:%M', time.gmtime(last))} GMT+0</time></span>"
                 if last else "<b>—</b><span>последний отчёт</span>")
    hero = (
        "<div class=hero id=hero><div class=txt><h1>Отчёты об ошибках FossAi</h1>"
        "<p>Открытый список сбоев и профилей оборудования, которые присылают машины с FossAi. "
        "Отправка включается в «Параметры → Конфиденциальность → Диагностика»; имён, IP, MAC и серийных номеров в отчётах нет.</p>"
        "<details><summary>Подробнее</summary><p>Если система перезапустилась после ошибки, отчёт появляется здесь сам. "
        "Описать, что вы делали, можно в «Параметры → Конфиденциальность → Отправить отчёт сейчас». "
        "Без сети сохраните отчёт в файл (кнопка «Сохранить отчёт в файл» там же), скопируйте его на флешку "
        "и прикрепите отсюда с любого компьютера.</p></details></div>"
        f"<div class=cta><button class=btn id=attach type=button>{UPLOAD_ICON}Прикрепить отчёт</button>"
        "<span class=hint>файл .fbr до 256 КБ, или перетащите его сюда</span>"
        "<input id=file type=file accept='.fbr' hidden></div></div>"
        "<div id=up role=status aria-live=polite></div>"
        "<div class=tiles>"
        f"<div class=tile><b>{machines}</b><span>{plural(machines, 'машина поделилась статистикой', 'машины поделились статистикой', 'машин поделились статистикой')}</span></div>"
        f"<div class=tile><b>{total}</b><span>{plural(total, 'отчёт', 'отчёта', 'отчётов')}</span></div>"
        f"<div class=tile>{last_tile}</div></div>"
    )
    note = ""
    more = ""
    if showing_demo:
        rows = demo.list(kind)
        note = ("<p class=note>Настоящих отчётов пока нет. Ниже — <b>демо-примеры</b> каждого типа, "
                "чтобы было видно, как выглядит отчёт; они не настоящие, не хранятся в базе и не уходят в GitHub, "
                "и исчезнут, как только придёт первый настоящий отчёт.</p>")
    else:
        rows = store.reports(kind, offset=offset)
        if len(rows) == PAGE:
            q = f"kind={kind}&" if kind else ""
            more = f"<p class=pager><a href='./?{q}offset={offset + PAGE}'>Дальше →</a></p>"
    cards = "".join(render_card(r, "") for r in rows)
    head = "".join(f"<th>{h}</th>" for h in ("Время", "Тип", "Заголовок", "ОС", "ЦП", "Видео", "Машина", "Повторов"))
    trows = "".join(render_row(r, "") for r in rows)
    tools = (
        "<div class=tools><input id=q type=search placeholder='Поиск: процессор, видеокарта, ОС, заголовок…' autocomplete=off>"
        "<div class=views><button data-v=cards>Карточки</button><button data-v=list>Список</button><button data-v=table>Таблица</button></div>"
        "<span class=found>Показано: <b id=found>0</b> · машин: <b id=fm>0</b></span></div>"
    )
    body = f"<nav class=tabs aria-label='Тип отчёта'>{''.join(tabs)}</nav>" + note + (
        tools + f"<div id=view data-view=cards><div class=grid>{cards}</div>"
        f"<div class='tw tbl'><table><tr>{head}</tr>{trows}</table></div></div>"
        "<p id=none class='empty hide'>Ничего не найдено среди загруженных отчётов.</p>"
        if cards else "<p class=empty>Отчётов этого типа пока нет.</p>"
    ) + more
    return page("FossAi — отчёты об ошибках", body, hero)


def render_group(store, sig):
    g = store.group(sig)
    if g is None:
        return None
    reports = store.reports(sig=sig, limit=200)
    issue = f"<a href='{esc(g['issue'])}'>GitHub Issue</a>" if g.get("issue") else ""
    body = (
        f"<p class=back><a href='../'>← ко всем отчётам</a></p><h2 class=t>{esc(g['title'])}</h2>"
        f"<div class=meta>{kind_badge(g['kind'])}<span>{g['count']} {plural(g['count'], 'раз', 'раза', 'раз')}</span>"
        f"<span>впервые {tm(g['first_seen'])}</span><span>последний раз {tm(g['last_seen'])}</span>{issue}</div>"
        f"<div class=grid>{''.join(render_card(r, '../') for r in reports)}</div>"
    )
    return page(g["title"], body)


def mono_head(text, keep=30):
    """A monospace block; a long one shows its beginning and folds the rest."""
    lines = (text or "").rstrip().splitlines()
    if len(lines) <= keep + 5:
        return f"<pre>{esc(chr(10).join(lines))}</pre>"
    return (f"<pre>{esc(chr(10).join(lines[:keep]))}</pre><details><summary>Показать ещё {len(lines) - keep} строк</summary>"
            f"<pre>{esc(chr(10).join(lines[keep:]))}</pre></details>")


def mono_tail(text, keep=30):
    """A log: the newest lines (the end) are shown, the older ones folded."""
    lines = (text or "").rstrip().splitlines()
    if len(lines) <= keep + 5:
        return f"<pre>{esc(chr(10).join(lines))}</pre>"
    return (f"<details><summary>Более ранние строки: {len(lines) - keep}</summary><pre>{esc(chr(10).join(lines[:-keep]))}</pre></details>"
            f"<pre>{esc(chr(10).join(lines[-keep:]))}</pre>")


def dl(rows):
    items = "".join(f"<dt>{esc(k)}</dt><dd>{v}</dd>" for k, v in rows if v)
    return f"<dl>{items}</dl>" if items else ""


def table(head, rows):
    if not rows:
        return ""
    th = "".join(f"<th>{esc(h)}</th>" for h in head)
    body = "".join("<tr>" + "".join(f"<td>{c}</td>" for c in row) + "</tr>" for row in rows)
    return f"<div class=tw><table><tr>{th}</tr>{body}</table></div>"


def render_drivers(store):
    """/drivers: across all machines that sent a hardware profile (the newest
    report of each) - which devices have no driver and how many machines they
    are on, and which drivers at work are taken from Linux. The list of what to
    write natively."""
    machines = store.hardware_latest()
    missing, linux = {}, {}
    for rid, hw in machines:
        for d in no_driver_list(hw):
            m = missing.setdefault((d["bus"], d["id"] or d["name"]), {"d": d, "ids": [], "subs": set()})
            m["ids"].append(rid)
            if d["subsystem"] not in ("", "-"):
                m["subs"].add(d["subsystem"])
        for origin, names in origin_summary(hw).items():
            if origin in ("linux-port", "linux-layer"):
                for name in names:
                    linux.setdefault(name, {"origin": origin, "ids": []})["ids"].append(rid)

    def links(ids):
        return " ".join(f"<a href='./r/{i}'>#{i}</a>" for i in ids[:6]) + (" …" if len(ids) > 6 else "")

    n = len(machines)
    out = ["<p class=back><a href='./'>← ко всем отчётам</a></p><h2 class=t>Драйверы: чего нет и что взято из Linux</h2>",
           f"<p class=muted>По последнему профилю железа каждой из {n} {plural(n, 'машины', 'машин', 'машин')}, приславших его.</p>"]
    rows = sorted(missing.values(), key=lambda m: (-len(m["ids"]), m["d"]["name"]))
    out.append("<section><h3>Нет драйвера</h3>" + (table(
        ["Устройство", "Тип", "vendor:device", "Подсистемы", "Машин", "Отчёты"],
        [[f"<b>{esc(m['d']['name'])}</b>", esc(m["d"]["kind"]), f"<code>{esc(m['d']['id'])}</code>",
          " ".join(f"<code>{esc(s)}</code>" for s in sorted(m["subs"])[:4]), esc(len(m["ids"])), links(m["ids"])] for m in rows])
        if rows else "<p class=muted>Нет данных или у всех всё работает.</p>") + "</section>")
    rows = sorted(linux.items(), key=lambda kv: (-len(kv[1]["ids"]), kv[0]))
    out.append("<section><h3>Работает через Linux</h3>" + (table(
        ["Драйвер", "Происхождение", "Машин", "Отчёты"],
        [[f"<code>{esc(name)}</code>", origin_badge(v["origin"]), esc(len(v["ids"])), links(v["ids"])] for name, v in rows])
        if rows else "<p class=muted>Нет данных.</p>") + "</section>")
    return page("Драйверы", "".join(out))


def render_submissions(store):
    """/driver-submissions: drivers sent with `ddk submit`, newest first, and
    the button to upload a file that `ddk submit` left on a Desktop."""
    rows = store.submissions()
    hero = (
        "<div class=hero id=hero><div class=txt><h1>Присланные драйверы</h1>"
        "<p>Драйверы, которые собрали и проверили прямо в FossAi набором для драйверов (DDK, <code>ddk submit</code>): "
        "исходники драйвера Linux или свой по шаблону, журналы <code>ddk run</code> и <code>ddk test</code>, id карт и перепись устройств без личных данных. "
        "Разработчики включают их в сборку командой <code>cargo xtask ddk-import</code>.</p>"
        "<details><summary>Без сети</summary><p><code>ddk submit</code> без сети кладёт файл <code>FossAi-driver-*.fbr</code> на рабочий стол: "
        "перенесите его на любой компьютер и прикрепите здесь.</p></details></div>"
        f"<div class=cta><button class=btn id=attach type=button>{UPLOAD_ICON}Загрузить файл</button>"
        "<span class=hint>файл .fbr от ddk submit, до 8 МБ</span>"
        "<input id=file type=file accept='.fbr' hidden></div></div>"
        "<div id=up role=status aria-live=polite></div>"
    )
    body = ("<section>" + (table(
        ["#", "Получен", "Драйвер", "Карты", "FossAi", "Файлов", "Проверка", "GitHub"],
        [[f"<a href='./driver-submissions/{r['id']}'>#{r['id']}</a>", tm(r["received"]),
          f"<a href='./driver-submissions/{r['id']}'><b>{esc(r['name'])}</b></a>" + (" " + FILE_BADGE if r.get("source") == "file" else ""), pci_chips(r["pci"], 2),
          esc((r.get("os_version") or "").removeprefix("FossAi ")), esc(r["files"]), test_badge(r.get("test")),
          issue_link(r.get("issue"))] for r in rows])
        if rows else "<p class=muted>Пока ничего не прислали.</p>") + "</section>")
    return page("Присланные драйверы — FossAi", body, hero)


def pci_chips(ids, keep=0):
    """vendor:device ids as chips; `keep` - how many before "ещё N"."""
    ids = (ids or "").split()
    shown = ids[:keep] if keep and len(ids) > keep else ids
    more = f"<span title='{esc(' '.join(ids))}'>ещё {len(ids) - len(shown)}</span>" if len(shown) < len(ids) else ""
    return "<div class='chips ids'>" + "".join(f"<span><code>{esc(i)}</code></span>" for i in shown) + more + "</div>"


def test_badge(line):
    """"3 of 3 passed" of `ddk test` in words."""
    m = re.match(r"(\d+) of (\d+) passed", line or "")
    if not m:
        return "<span class=muted>нет</span>"
    good = m.group(1) == m.group(2)
    return f"<span class='{'ok' if good else 'warn'}'>{m.group(1)} из {m.group(2)}</span>"


def issue_link(url):
    if not url:
        return "—"
    m = re.search(r"/issues/(\d+)$", url)
    return f"<a href='{esc(url)}' rel='noopener noreferrer'>{'issue #' + m.group(1) if m else 'issue'}</a>"


def folded(title, text, opened=False):
    """A long text under its title: closed, it takes one line of the page."""
    text = (text or "").strip()
    if not text:
        return ""
    n = len(text.splitlines())
    return (f"<section class=fold><details{' open' if opened else ''}><summary><b>{esc(title)}</b>"
            f"<span class=muted>{n} {plural(n, 'строка', 'строки', 'строк')}</span></summary><pre>{esc(text)}</pre></details></section>")


def size_text(n):
    return f"{n} Б" if n < 1024 else f"{n / 1024:.1f} КБ".replace(".", ",")


def render_submission(sub):
    meta = sub["meta"]
    lic = meta.get("licenses") or {}
    files = sorted((meta.get("sizes") or {}).items())
    name, sid = esc(meta.get("name")), sub["id"]
    rust = meta.get("lang") == "rust"
    checks, log = [], []
    for line in (meta.get("test") or "").splitlines():
        m = re.match(r"ddk test: (ok|FAIL\w*|fail\w*)\s+(.*)", line)
        if m and not log:
            good = m.group(1) == "ok"
            checks.append(f"<li class={'ok' if good else 'warn'}><span>{'✓' if good else '✗'}</span>{esc(m.group(2))}</li>")
        elif log or line.startswith("-- "):
            log.append(line)
    census = [row.split("\t") for row in (meta.get("census") or "").splitlines()]
    census = [r for r in census if len(r) >= 6]
    out = [
        "<p class=back><a href='../driver-submissions'>← к присланным драйверам</a></p>",
        f"<div class='hero drv'><div class=txt><h1>{name}</h1>{pci_chips(meta.get('pci'))}"
        f"<p>{tm(sub['received'])} · {'Rust' if rust else 'C, драйвер Linux'} · проверка {test_badge(test_line(meta))}</p></div>"
        f"<div class=cta><a class=btn href='../api/driver-submissions/{sid}/file'>Скачать .fbr</a></div></div>",
        "<section><h3>Сведения</h3>" + dl([
            ("Система", esc(meta.get("os"))), ("DDK", esc(meta.get("ddk"))), ("Исходники Linux", "" if rust else esc(meta.get("linux"))),
            ("Wi-Fi", "да" if meta.get("wifi") else ""),
            ("Таблица драйвера", pci_chips(meta.get("claims")) if (meta.get("claims") or "").split() != (meta.get("pci") or "").split() else ""),
            ("GitHub", issue_link(sub.get("issue"))), ("Принять в сборку", f"<code>cargo xtask ddk-import {sid}</code>")]) + "</section>",
        f"<section><h3>Проверка на машине автора</h3><ul class=checks>{''.join(checks)}</ul></section>" if checks else "",
        folded("Заметки автора (NOTES.md)", meta.get("notes"), True),
        f"<section><h3>Файлы <span class=muted>{len(files)}</span></h3>" + table(["Файл", "Размер", "Лицензия"],
            [[f"<code>{esc(f)}</code>", size_text(n), esc(lic.get(f) or "—")] for f, n in files]) + "</section>",
        folded("Модули", meta.get("modules")),
        folded("driver.cfg", meta.get("config")),
        folded("Журнал проверки (ddk test)", "\n".join(log) if checks else meta.get("test")),
        folded("Журнал запуска (ddk run)", meta.get("run_log")),
        (f"<section class=fold><details><summary><b>Устройства машины</b><span class=muted>{len(census)}</span></summary>" + table(
            ["Место", "vendor:device", "Устройство", "Драйвер", "Состояние"],
            [[f"<code>{esc(r[1])}</code>", f"<code>{esc(r[2])}</code>", esc(r[3]), esc(r[4]),
              f"<span class={'warn' if r[5] == 'none' else 'muted'}>{esc(CENSUS_STATES.get(r[5], r[5]))}</span>"] for r in census])
         + "</details></section>") if census else "",
    ]
    return page(f"Драйвер {meta.get('name')} — FossAi", "".join(out))


CENSUS_STATES = {"none": "нет драйвера", "active": "работает", "idle": "не используется", "not-needed": "не нужен"}


def origin_badge(origin):
    return f"<span class='{ORIGIN_CSS.get(origin, '')}'>{esc(ORIGIN_TITLES.get(origin, origin))}</span>" if origin else ""


def render_nodriver(hw):
    """'Нет драйвера' (what has no driver, with what to search for) and the
    summary of where the working drivers come from (11.12)."""
    if not isinstance(hw, dict) or not (hw.get("pci") or hw.get("input")):
        return ""
    missing = no_driver_list(hw)
    partial = partial_list(hw)
    summary = origin_summary(hw)
    out = ["<section id=nodriver><h3>Нет драйвера</h3>"]
    if missing:
        rows = []
        for d in missing:
            note = f"<br><small class=muted>{esc(d['note'])}</small>" if d.get("note") else ""
            sub = d["subsystem"] if d["subsystem"] not in ("", "-") else ""
            rows.append([f"<b>{esc(d['name'])}</b>", esc(d["kind"]), f"<code>{esc(d['id'])}</code>",
                         f"<code>{esc(sub)}</code>" if sub else "", esc(d["where"]),
                         f"<span class=warn>{esc(STATE_TITLES.get(d['state'], d['state']))}</span>{note}"])
        n = len(missing)
        out.append(f"<p>В ядре нет драйвера для {n} {plural(n, 'устройства', 'устройств', 'устройств')}. "
                   "Искать по <code>vendor:device</code> (подсистема уточняет плату, на которой стоит чип).</p>")
        out.append(table(["Устройство", "Тип", "vendor:device", "Подсистема", "Место", "Состояние"], rows))
    else:
        out.append("<p class=muted>Устройств без драйвера в отчёте нет.</p>")
    if partial:
        out.append("<h4>Работают не полностью</h4>" + table(
            ["Устройство", "Идентификатор", "Что не так"],
            [[f"<b>{esc(p['name'])}</b>", f"<code>{esc(p['id'])}</code>", esc(p["note"])] for p in partial]))
    linux = summary.get("linux-port", []) + summary.get("linux-layer", [])
    own = summary.get("native", [])
    unknown = summary.get("unknown", [])
    out.append("<h4>Происхождение драйверов</h4>" + dl([
        ("Через Linux", f"{len(linux)} {plural(len(linux), 'драйвер', 'драйвера', 'драйверов')}"
                        + (f": {esc(', '.join(linux))}" if linux else "")),
        ("Свои", f"{len(own)}: {esc(', '.join(own))}" if own else ""),
        ("Не определено", esc(", ".join(unknown))),
    ]))
    out.append("</section>")
    return "".join(out)


def render_report(r, dump, base):
    hw = load_json(r.get("hardware")) or {}
    brief = hw_brief(hw)
    comps = load_json(r.get("components")) or []
    rid = r["id"]
    demo = r.get("demo")

    meta = [kind_badge(r["kind"])]
    if demo:
        meta.append("<span class='b demo'>Демо-пример</span>")
    if r.get("source") == "file":
        meta.append(FILE_BADGE)
    meta.append(f"<span>{tm(r['received'])}</span>")
    if not demo:
        n = r.get("group_count", 1)
        meta.append(f"<a href='{base}g/{esc(r['sig'])}'>группа: {n} {plural(n, 'отчёт', 'отчёта', 'отчётов')}</a>")
    if r.get("issue"):
        meta.append(f"<a href='{esc(r['issue'])}'>GitHub Issue</a>")
    elif not demo and r["kind"] in ISSUE_KINDS:
        meta.append("<span class=muted>GitHub Issue не создан</span>")
    elif demo and r["kind"] in ISSUE_KINDS:
        meta.append("<span class=muted>демо в GitHub не отправляется</span>")

    out = [f"<p class=back><a href='{base}'>← ко всем отчётам</a></p>",
           f"<h2 class=t>{esc(card_title(r, hw))}</h2>", f"<div class=meta>{''.join(meta)}</div>"]
    if demo:
        out.append("<p class=note>Это демо-пример: так будет выглядеть настоящий отчёт этого типа. Данные выдуманы.</p>")

    # What happened.
    what = []
    head, log = split_dump(dump)
    if r["kind"] == "panic":
        f = panic_fields(r.get("text"))
        what.append(dl([("Причина", f"<code>{esc(f.get('reason'))}</code>" if f.get("reason") else ""),
                        ("Где", f"<code>{esc(f.get('location'))}</code>" if f.get("location") else ""),
                        ("Код", f"<code>{esc(f.get('code'))}</code>" if f.get("code") else ""),
                        ("Группа", f"<code>{esc(r['title'])}</code>")]))
        if head:
            what.append("<h4>Дамп паники</h4>" + mono_head(head))
    elif r["kind"] == "crash":
        what.append(dl([("Программа и сбой", f"<code>{esc(r['title'])}</code>")]))
        if r.get("text"):
            what.append("<h4>Строка журнала</h4>" + mono_head(r["text"]))
        if head and not log:
            what.append("<h4>Дамп</h4>" + mono_head(head))
    elif r["kind"] == "manual":
        what.append(f"<div class=quote>{esc(r.get('text') or '(пусто)')}</div>")
    else:
        what.append(f"<p>Профиль оборудования: машина присылает его один раз для каждой версии системы "
                    f"(здесь — {esc(r.get('os_version') or '?')}), чтобы было видно, на чём FossAi запускают.</p>")
    if dump:
        what.append(f"<p><a href='{esc(rid)}/dump'>Скачать дамп целиком ({len(dump.encode())} байт)</a></p>")
    out.append("<section><h3>Что случилось</h3>" + "".join(what) + "</section>")

    # System.
    out.append("<section><h3>Система</h3>" + dl([
        ("Версия", esc(f"FossAi {r['os_version']}") if r.get("os_version") else ""),
        ("Сборка", esc(r.get("os_build"))),
        ("Редакция", esc(r.get("os_edition"))),
        ("Архитектура", esc(r.get("os_arch"))),
        ("Компоненты", "<span class=chips>" + "".join(f"<span>{esc(c)}</span>" for c in comps) + "</span>" if comps else ""),
        ("Экран", esc(hw.get("screen"))),
        ("Видеодрайвер", esc(hw.get("display_driver"))),
        ("Получен", tm(r["received"])),
        ("Машина", f"<code>{esc(r['machine'])}</code>" if r.get("machine") else ""),
        ("Повторов", esc(r["seen_count"] - 1) + (f" (последний {tm(r['seen_at'])})" if r.get("seen_at") else "") if (r.get("seen_count") or 1) > 1 else ""),
    ]) + "</section>")

    # What has no driver and where the drivers come from (11.12).
    out.append(render_nodriver(hw))

    # Hardware.
    if hw:
        def obj(name):
            o = hw.get(name) if isinstance(hw.get(name), dict) else {}
            return esc(" ".join(str(v) for k, v in o.items() if known(v)))
        cpu = hw.get("cpu") if isinstance(hw.get("cpu"), dict) else {}
        parts = [dl([
            ("Процессор", esc(known(cpu.get("model")) or known(cpu.get("smbios")))),
            ("Потоков", esc(cpu.get("count") or "")),
            ("Память", esc(size_gib(hw.get("memory_mib")))),
            ("Модули памяти", "<br>".join(esc(m) for m in hw.get("memory_modules") or [])),
            ("Видео", esc(brief.get("gpu"))),
            ("Плата", obj("board")),
            ("Система", obj("system")),
            ("BIOS", obj("bios")),
            ("Мониторы", "<br>".join(esc(m) for m in hw.get("monitors") or [])),
            ("Сетевая карта", esc(hw.get("network_oui") and f"производитель {hw['network_oui']}")),
        ])]
        pci = [d for d in hw.get("pci") or [] if isinstance(d, dict)]
        state_cls = {"active": "ok", "none": "warn"}
        parts.append(f"<h4>PCI-устройства ({len(pci)})</h4>" + table(
            ["Адрес", "Устройство", "vendor:device", "Подсистема", "Класс", "Драйвер", "Происхождение", "Состояние"],
            [[esc(d.get("address")), esc(describe_device(d)[0]), f"<code>{esc(d.get('id'))}</code>",
              f"<code>{esc(d.get('subsystem'))}</code>" if d.get("subsystem") not in (None, "", "-") else "",
              esc(d.get("class")), esc(d.get("driver")), origin_badge(driver_origin(d)),
              f"<span class='{state_cls.get(d.get('state'), '')}'>{esc(STATE_TITLES.get(d.get('state'), d.get('state')))}</span>"]
             for d in pci],
        ) if pci else "")
        usb = [d for d in hw.get("usb") or [] if isinstance(d, dict)]
        parts.append(f"<h4>USB ({len(usb)})</h4>" + table(
            ["vendor:product", "Тип", "Драйвер", "Происхождение"],
            [[f"<code>{esc(d.get('id'))}</code>", esc(d.get("kind")), esc(d.get("driver")), origin_badge(driver_origin(d))]
             for d in usb]) if usb else "")
        inputs = input_devices(hw)
        parts.append(f"<h4>Устройства ввода (PS/2, I2C) ({len(inputs)})</h4>" + table(
            ["Подключение", "Идентификатор", "Устройство", "Драйвер", "Происхождение", "Состояние"],
            [[esc(d.get("place")), f"<code>{esc(d.get('id'))}</code>", esc(d.get("what")), esc(d.get("driver")),
              origin_badge(driver_origin(d)),
              f"<span class='{state_cls.get(d.get('state'), '')}'>{esc(STATE_TITLES.get(d.get('state'), d.get('state')))}</span>"]
             for d in inputs]) if inputs else "")
        disks = [d for d in hw.get("disks") or [] if isinstance(d, dict)]
        parts.append("<h4>Диски</h4>" + table(
            ["Тип", "Размер"], [[esc(d.get("kind")), esc(d.get("size"))] for d in disks]) if disks else "")
        out.append("<section><h3>Оборудование</h3>" + "".join(parts) + "</section>")

    # Journal.
    journal = log or r.get("log")
    out.append("<section><h3>Журнал</h3>" + (
        ("<p class=muted>Последние строки журнала ядра перед ошибкой; новые — внизу.</p>" if log else "") + mono_tail(journal)
        if journal else "<p class=muted>Журнал с этим отчётом не прислан.</p>") + "</section>")
    if not demo:
        out.append(f"<p class=muted>Исходные данные: <a href='{base}api/report/{rid}'>JSON</a></p>")
    return page(f"Отчёт {rid}: {card_title(r, hw)}", "".join(out))


# ── HTTP ─────────────────────────────────────────────────────────────────────


class Handler(BaseHTTPRequestHandler):
    server_version = "freeos-bugs/2"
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
        self.send_header("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; script-src 'self'; connect-src 'self'; img-src 'self'; frame-ancestors 'none'")
        self.send_header("Referrer-Policy", "no-referrer")
        for k, v in (extra or {}).items():
            self.send_header(k, v)
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    def json(self, status, value):
        self.send(status, json.dumps(value, ensure_ascii=False), "application/json; charset=utf-8")

    def not_found(self, what):
        return self.send(404, page(what, f"<p class=back><a href='/bugs/'>← ко всем отчётам</a></p><p>{esc(what)}.</p>"))

    def do_POST(self):
        path = urllib.parse.urlsplit(self.path).path
        if path in ("/api/upload", "/api/upload/"):
            return self.upload()
        if path in ("/api/driver-submit", "/api/driver-submit/"):
            return self.driver_submit()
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
        rid, sig, new_group, duplicate = self.server.store.add(report)
        if duplicate:
            # Answered like a success (an old client takes 200 as "sent"); the new one reads `duplicate`.
            print(f"report #{rid} seen again from the same machine: {report['title'][:120]}", flush=True)
            return self.json(200, {"id": rid, "duplicate": True, "status": "duplicate", "url": f"{PUBLIC_URL}r/{rid}"})
        print(f"report #{rid} {report['kind']} group {sig}{' (new)' if new_group else ''}: {report['title'][:120]}", flush=True)
        self.server.github.submit(rid, report["kind"])
        self.json(201, {"id": rid, "group": sig, "url": f"{PUBLIC_URL}r/{rid}"})

    def driver_submit(self, body=None, source=None):
        """A driver from `ddk submit` (the raw .fbr) or uploaded by a person
        (`upload`, source 'file')."""
        srv = self.server
        if body is None:
            try:
                length = int(self.headers.get("Content-Length", "-1"))
            except ValueError:
                length = -1
            if length < 0:
                return self.json(411, {"error": "Content-Length required"})
            if length > MAX_SUBMIT:
                return self.json(413, {"error": E_BIG_FILE})
            if not srv.submit_limiter.allow(self.client()):
                return self.json(429, {"error": E_RATE_FILE})
            body = self.rfile.read(length)
        obj = parse_fbr(body, load_keys(srv.keys_file), MAX_SUBMIT, MAX_SUBMIT_INFLATE)
        if obj is None:
            return self.json(400, {"error": E_BAD_FILE if source == "file" else E_BAD_SUBMIT})
        got, err = validate_submission(obj)
        if err:
            return self.json(400, {"error": err})
        if not srv.submit_global.allow("*"):
            return self.json(429, {"error": E_RATE_FILE})
        nonce, meta, files = got
        sid = srv.store.add_submission(nonce, meta, len(body), body, source)
        if sid is None:
            return self.json(409, {"error": "Этот драйвер уже прислан", "duplicate": True})
        print(f"driver submission #{sid}: {meta['name']} {meta['pci']}, {len(files)} files, test {test_line(meta)}", flush=True)
        srv.github.driver_submitted(sid)
        self.json(201, {"id": sid, "kind": "driver-submission", "url": f"{PUBLIC_URL}driver-submissions/{sid}"})

    def upload(self):
        """A .fbr report file (the raw body, or the first file of a multipart
        form); goes the same way as a report the client sent. A driver from
        `ddk submit` (21.12) goes to `driver_submit`."""
        srv = self.server
        try:
            length = int(self.headers.get("Content-Length", "-1"))
        except ValueError:
            length = -1
        if length < 0:
            return self.json(411, {"error": "Content-Length required"})
        if length > MAX_SUBMIT + 1024:
            return self.json(413, {"error": E_BIG_FILE})
        if not srv.upload_limiter.allow(self.client()) or not srv.upload_global.allow("*"):
            return self.json(429, {"error": E_RATE_FILE})
        body = self.rfile.read(length)
        ctype = self.headers.get("Content-Type", "")
        if ctype.lower().startswith("multipart/form-data"):
            body = multipart_file(body, ctype)
        if body is not None and (len(body) > MAX_UPLOAD or re.search(rb'"kind"\s*:\s*"driver-submission"', zlib_peek(body))):
            return self.driver_submit(body, "file")
        if body is None or len(body) > MAX_UPLOAD:
            return self.json(400, {"error": E_BAD_FILE})
        nonce, report = validate_file(body, load_keys(srv.keys_file))
        if report is None:
            return self.json(400, {"error": E_BAD_FILE})
        if srv.store.nonce_seen(nonce):
            return self.json(409, {"error": E_DUP_FILE, "duplicate": True})
        if srv.store.count_since(int(time.time()) - 86400) >= DAILY_CAP:
            return self.json(429, {"error": E_RATE_FILE})
        rid, sig, new_group, duplicate = srv.store.add(report)
        srv.store.nonce_add(nonce)
        if duplicate:
            print(f"uploaded file: report #{rid} seen again from the same machine", flush=True)
            return self.json(409, {"error": E_DUP_FILE, "duplicate": True, "id": rid, "url": f"{PUBLIC_URL}r/{rid}"})
        print(f"report #{rid} (file) {report['kind']} group {sig}{' (new)' if new_group else ''}: {report['title'][:120]}", flush=True)
        srv.github.submit(rid, report["kind"])
        self.json(201, {"id": rid, "group": sig, "url": f"{PUBLIC_URL}r/{rid}", "source": "file"})

    def do_HEAD(self):
        self.do_GET()

    def do_GET(self):
        parts = urllib.parse.urlsplit(self.path)
        path = parts.path
        query = urllib.parse.parse_qs(parts.query)
        store = self.server.store
        demo = self.server.demo
        if path in ("/", ""):
            kind = query.get("kind", [None])[0]
            kind = kind if kind in KINDS else None
            try:
                offset = max(0, int(query.get("offset", ["0"])[0]))
            except ValueError:
                offset = 0
            return self.send(200, render_index(store, demo, kind, offset))
        if path in ("/drivers", "/drivers/"):
            return self.send(200, render_drivers(store))
        if path in ("/driver-submissions", "/driver-submissions/"):
            return self.send(200, render_submissions(store))
        m = re.fullmatch(r"/driver-submissions/(\d+)", path)
        if m:
            sub = store.submission(int(m.group(1)))
            if not sub:
                return self.not_found("Нет такого присланного драйвера")
            if "lang" not in sub["meta"]:
                obj = parse_fbr(store.submission_file(sub["id"]) or b"", load_keys(self.server.keys_file), MAX_SUBMIT, MAX_SUBMIT_INFLATE)
                got = validate_submission(obj)[0] if obj else None
                if got:
                    sub["meta"] = got[1]
                    store.set_submission_meta(sub["id"], got[1])
            return self.send(200, render_submission(sub))
        if path == "/api/driver-submissions":
            return self.json(200, store.submissions())
        m = re.fullmatch(r"/api/driver-submissions/(\d+)/file", path)
        if m:
            data = store.submission_file(m.group(1))
            if data is None:
                return self.send(404, "no file", "text/plain; charset=utf-8")
            return self.send(200, data, "application/octet-stream",
                             {"Content-Disposition": f"attachment; filename=FossAi-driver-{m.group(1)}.fbr"})
        if path == "/app.js":
            # An external file: the front nginx allows scripts only from 'self'.
            return self.send(200, JS, "application/javascript; charset=utf-8")
        m = re.fullmatch(r"/g/([0-9a-f]{16})", path)
        if m:
            body = render_group(store, m.group(1))
            return self.send(200, body) if body else self.not_found("Нет такой группы")
        m = re.fullmatch(r"/r/(\d+|demo-[a-z0-9-]+)", path)
        if m:
            key = m.group(1)
            r = demo.get(key) if key.startswith("demo-") else store.report(int(key))
            if r is None:
                return self.not_found("Нет такого отчёта")
            dump = r.get("dump_text") if r.get("demo") else (store.dump(r["id"]) if r.get("dump_size") else None)
            return self.send(200, render_report(r, dump, "../"))
        m = re.fullmatch(r"/r/(\d+|demo-[a-z0-9-]+)/dump", path)
        if m:
            key = m.group(1)
            if key.startswith("demo-"):
                r = demo.get(key)
                data = r.get("dump_text") if r else None
            else:
                data = store.dump(int(key))
            if not data:
                return self.send(404, "no dump", "text/plain; charset=utf-8")
            return self.send(200, data, "text/plain; charset=utf-8",
                             {"Content-Disposition": f"attachment; filename=freeos-dump-{key}.txt"})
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
        if path == "/api/stats":
            return self.json(200, {"machines": store.machines(), "reports": store.kind_counts()})
        if path == "/api/health":
            return self.json(200, {"ok": True, "github": bool(self.server.github.enabled), "demo": len(demo.rows)})
        return self.not_found("Такой страницы нет")


def zlib_peek(body):
    """The first inflated bytes of a .fbr (the kind of the file), or b''."""
    if len(body) < FBR_HEAD + 32 or body[:4] != b"FBR1":
        return b""
    try:
        return zlib.decompressobj().decompress(body[FBR_HEAD:-32], 4096)
    except zlib.error:
        return b""


def multipart_file(body, ctype):
    """The bytes of the first file part of a multipart/form-data body, or None."""
    m = re.search(r'boundary="?([^";]+)"?', ctype)
    if not m or len(m.group(1)) > 200:
        return None
    parts = body.split(b"--" + m.group(1).encode("latin-1"))
    for part in parts[1:]:
        head, sep, data = part.partition(b"\r\n\r\n")
        if sep and b"filename=" in head.lower():
            return data[:-2] if data.endswith(b"\r\n") else data
    return None


def make_server(host, port, data, demo_dir=None, github=None):
    os.makedirs(data, exist_ok=True)
    server = ThreadingHTTPServer((host, port), Handler)
    server.daemon_threads = True
    server.store = Store(data)
    server.limiter = Limiter()
    server.upload_limiter = Limiter(UPLOAD_RATE)
    server.upload_global = Limiter([(86400, UPLOAD_DAILY_CAP)])
    server.submit_limiter = Limiter(SUBMIT_RATE)
    server.submit_global = Limiter([(86400, SUBMIT_DAILY_CAP)])
    server.keys_file = None
    server.demo = Demo(demo_dir or os.path.join(HERE, "demo"))
    server.github = github or GitHub(server.store)
    return server


def main():
    parser = argparse.ArgumentParser(description="FreeOS bug tracker")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=5290)
    parser.add_argument("--data", default="/var/lib/freeos-bugs")
    parser.add_argument("--demo", default=os.path.join(HERE, "demo"), help="directory of demo reports (*.json)")
    args = parser.parse_args()
    server = make_server(args.host, args.port, args.data, args.demo)
    print(f"freeos-bugs: listening on {args.host}:{args.port}, data in {args.data}, "
          f"github {'on, ' + server.github.repo + (' (app)' if server.github.app else '') if server.github.enabled else 'off (no GITHUB_TOKEN)'}, "
          f"demo reports: {len(server.demo.rows)}", flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
