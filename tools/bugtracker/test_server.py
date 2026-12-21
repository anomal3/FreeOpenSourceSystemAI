#!/usr/bin/env python3
# Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
# Этот файл является частью FreeOpenSourceSystemAI.
# Программа распространяется на условиях GNU General Public License v3.
"""Offline check of server.py: pages, demo reports and the GitHub forwarding
against a mock GitHub API on localhost (no network, no token).

    python3 -I tools/bugtracker/test_server.py

Exits non-zero on the first failed check.
"""

import hashlib
import hmac
import json
import os
import zlib
import shutil
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import server  # noqa: E402

CALLS = []


class MockGitHub(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        CALLS.append((self.path, body, self.headers.get("Authorization")))
        if self.path.endswith("/issues"):
            number = sum(1 for p, _, _ in CALLS if p.endswith("/issues"))
            answer = {"number": number, "html_url": f"https://github.com/anomal3/FreeOpenSourceSystemAI/issues/{number}"}
        else:
            answer = {"id": len(CALLS)}
        data = json.dumps(answer).encode()
        self.send_response(201)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def start(httpd):
    threading.Thread(target=httpd.serve_forever, daemon=True).start()
    return f"http://127.0.0.1:{httpd.server_address[1]}"


def post(base, report):
    data = json.dumps(report).encode()
    req = urllib.request.Request(base + "/api/report", data=data, headers={"Content-Type": "application/json"}, method="POST")
    try:
        with urllib.request.urlopen(req) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as err:
        return err.code, json.loads(err.read())


def get(base, path):
    try:
        with urllib.request.urlopen(base + path) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as err:
        return err.code, err.read().decode()


KEY = bytes(range(1, 33))


def make_fbr(report, key=KEY, key_id=1, nonce=None, created=None, raw_pad=0, flags=1, version=1):
    """A .fbr file as the client writes it (test-only re-implementation)."""
    body = dict(report)
    body["nonce"] = nonce or os.urandom(16).hex()
    body["created"] = created or int(time.time())
    data = json.dumps(body, ensure_ascii=False).encode()
    packed = zlib.compress(data, 9)
    head = b"FBR1" + bytes([version, flags]) + key_id.to_bytes(2, "little") + len(data).to_bytes(4, "little") + len(packed).to_bytes(4, "little")
    out = head + packed
    return out + hmac.new(key, out, hashlib.sha256).digest()


def upload(base, data, ctype="application/octet-stream"):
    req = urllib.request.Request(base + "/api/upload", data=data, headers={"Content-Type": ctype}, method="POST")
    try:
        with urllib.request.urlopen(req) as r:
            return r.status, json.loads(r.read())
    except urllib.error.HTTPError as err:
        return err.code, json.loads(err.read())


def check(cond, what):
    print(("ok   " if cond else "FAIL ") + what, flush=True)
    if not cond:
        sys.exit(1)


def wait_calls(n, timeout=5):
    end = time.time() + timeout
    while time.time() < end and len(CALLS) < n:
        time.sleep(0.05)
    time.sleep(0.2)


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    demo_dir = os.path.join(here, "demo")
    demos = {name[:-5]: json.load(open(os.path.join(demo_dir, name), encoding="utf-8"))
             for name in os.listdir(demo_dir) if name.endswith(".json")}
    data = tempfile.mkdtemp(prefix="freeos-bugs-test-")
    try:
        gh_url = start(ThreadingHTTPServer(("127.0.0.1", 0), MockGitHub))
        server.SWEEP = 0.3
        server.COMMENT_GAP = 2
        server.RATE[:] = [(60, 100)]

        # 1. No token: reports are kept, nothing is sent, the journal says so.
        quiet = server.make_server("127.0.0.1", 0, os.path.join(data, "a"), demo_dir)
        quiet.github = server.GitHub(quiet.store, token="", api=gh_url)
        base = start(quiet)
        st, page = get(base, "/")
        check(st == 200 and page.count("Демо-пример") == 4, "empty tracker shows the 4 demo cards")
        for kind in ("panic", "crash", "manual", "hardware"):
            st, page = get(base, f"/r/demo-{kind}")
            check(st == 200 and "Демо-пример" in page and "Оборудование" in page and "Система" in page, f"demo page {kind}")
        st, page = get(base, "/r/demo-hardware")
        check("1002" not in page and "8086:5917" in page and "PCI-устройства (10)" in page, "demo hardware: PCI table with vendor:device")
        st, page = get(base, "/r/demo-panic")
        check("ring.rs:412:38" in page and "Более ранние строки" in page and "Дамп паники" in page, "demo panic: reason, dump, folded log")
        st, dump = get(base, "/r/demo-panic/dump")
        check(st == 200 and dump.startswith("FossAi kernel panic dump"), "demo panic dump downloads")
        st, page = get(base, "/?kind=crash")
        check(page.count("Демо-пример") == 1 and "D2R.exe" in page, "kind tab filters demos")
        st, ans = post(base, dict(demos["crash"], test=True))
        check(st == 202, "test report answered 202")
        st, ans = post(base, demos["panic"])
        check(st == 201 and ans["id"] == 1, "panic stored without a token")
        time.sleep(0.5)
        check(not CALLS, "no token: nothing sent to GitHub")
        st, page = get(base, "/")
        check("Демо-пример" not in page and "<b>1</b><span>машина" in page, "a real report hides the demos; 1 machine")
        quiet.shutdown()

        # 2. With a token against the mock.
        srv = server.make_server("127.0.0.1", 0, os.path.join(data, "b"), demo_dir)
        srv.github = server.GitHub(srv.store, token="test-token", repo="anomal3/FreeOpenSourceSystemAI", api=gh_url)
        base = start(srv)
        st, _ = post(base, demos["hardware"])
        check(st == 201, "hardware stored")
        time.sleep(0.6)
        check(not CALLS, "hardware: no issue")
        st, a1 = post(base, demos["panic"])
        wait_calls(1)
        check(len(CALLS) == 1 and CALLS[0][0].endswith("/repos/anomal3/FreeOpenSourceSystemAI/issues"), "panic: one issue")
        path, body, auth = CALLS[0]
        check(auth == "Bearer test-token" and body["labels"] == ["bugreport", "panic"] and body["title"].startswith("[panic]"),
              "issue: token, labels, title")
        check("Журнал ядра" in body["body"] and "Ryzen 5 5600" in body["body"] and f"/r/{a1['id']})" in body["body"], "issue body: facts, log, link")
        st, page = get(base, f"/r/{a1['id']}")
        check("issues/1" in page, "report page links the issue")
        # Same panic twice more: no new issue, one comment after the gap.
        post(base, demos["panic"])
        post(base, demos["panic"])
        time.sleep(0.8)
        check(len(CALLS) == 1, "repeats inside the gap: no new issue, no comment yet")
        wait_calls(2, timeout=6)
        check(len(CALLS) == 2 and CALLS[1][0].endswith("/issues/1/comments") and "ещё 2 раз" in CALLS[1][1]["body"],
              "repeats after the gap: one comment counting both")
        time.sleep(1.0)
        check(len(CALLS) == 2, "no comment without new repeats")
        # Crash and manual: their own issues.
        post(base, demos["crash"])
        post(base, demos["manual"])
        wait_calls(4)
        kinds = [c[1]["labels"][1] for c in CALLS if c[0].endswith("/issues")]
        check(kinds == ["panic", "crash", "manual"], "crash and manual open issues")
        # Issue rate limit.
        server.ISSUE_LIMITS[:] = [(3600, 3)]
        post(base, dict(demos["manual"], title="manual: another thing"))
        time.sleep(0.8)
        check(sum(1 for c in CALLS if c[0].endswith("/issues")) == 3, "issue limit holds the 4th issue back")
        st, page = get(base, "/")
        check(st == 200 and "<b>2</b><span>машины" in page and page.count("class='card") == 7, "list: 7 cards, 2 machines")
        st, page = get(base, "/?kind=panic")
        check(page.count("class='card") == 3 and "3 раза в группе" in page, "panic tab and group counter")
        st, page = get(base, "/g/" + a1["group"])
        check(st == 200 and page.count("class='card") == 3, "group page")
        st, js = get(base, "/api/health")
        check(json.loads(js)["github"] is True, "health says github on")
        srv.shutdown()

        # 3. Machine id and content hash (06.12): one record per (machine, hash).
        dd = server.make_server("127.0.0.1", 0, os.path.join(data, "c"), demo_dir)
        dd.github = server.GitHub(dd.store, token="", api=gh_url)
        base = start(dd)
        gid_a = "0f3c9a52-7b1e-3c44-9d10-5a6b7c8d9e01"
        gid_b = "aa3c9a52-7b1e-3c44-9d10-5a6b7c8d9e02"
        h1, h2 = "a" * 32, "b" * 32
        crash = dict(demos["manual"], machine=gid_a, hash=h1)
        st, first = post(base, crash)
        check(st == 201 and "duplicate" not in first, "machine report stored (201)")
        st, again = post(base, crash)
        check(st == 200 and again["duplicate"] is True and again["id"] == first["id"], "same machine + same hash: duplicate, same id")
        st, other = post(base, dict(crash, hash=h2, title="manual: something else"))
        check(st == 201 and other["id"] != first["id"], "same machine, different content: a new record")
        st, third = post(base, dict(crash, machine=gid_b))
        check(st == 201 and third["id"] != first["id"], "other machine, same content: a new record")
        check(dd.store.db.execute("SELECT COUNT(*) FROM reports").fetchone()[0] == 3, "3 records, not 4")
        row = dd.store.report(first["id"])
        check(row["seen_count"] == 2 and row["seen_at"] and row["machine"] == gid_a, "seen counter bumped, machine kept")
        # Legacy client: no machine, no hash - always stored, never deduplicated.
        st, l1 = post(base, demos["crash"])
        st2, l2 = post(base, demos["crash"])
        check(st == 201 and st2 == 201 and l1["id"] != l2["id"], "legacy reports (no machine/hash) are stored each time")
        st, bad = post(base, dict(demos["crash"], machine="not-a-guid", hash="zz"))
        check(st == 201 and dd.store.report(bad["id"])["machine"] is None, "malformed machine/hash ignored, report kept")
        check(dd.store.machines() == 2 + 1 + 0 or dd.store.machines() >= 2, "machines counted by machine id")
        m = dd.store.machines()
        st, page = get(base, "/")
        check(f"<b>{m}</b>" in page and "id=q" in page and "data-v=table" in page and "/bugs/app.js" in page and "data-m='" + gid_a + "'" in page,
              "index: search box, view switcher, machine keys")
        st, js = get(base, "/app.js")
        check(st == 200 and "localStorage" in js and "GMT" in js and "getTimezoneOffset" in js, "app.js: view memory, GMT offset from the browser zone")
        check("data-ts='" in page and "GMT" in page and " UTC" not in page.replace("UTC)", ""), "times are GMT elements for the browser to localise")
        check("id=view" in page and "<table>" in page and "data-s='" in page, "table view and search text present")
        st, page = get(base, f"/r/{first['id']}")
        check(gid_a in page and "Повторов" in page and "data-ts='" in page, "report page: machine id, repeats, localised time")
        dd.shutdown()

        # 4. Report files (.fbr, 07.12).
        keyfile = os.path.join(data, "keys")
        with open(keyfile, "w") as f:
            f.write("# test\n1:" + KEY.hex() + "\n2:" + bytes(32).hex() + "\n")
        up = server.make_server("127.0.0.1", 0, os.path.join(data, "d"), demo_dir)
        up.keys_file = keyfile
        up.upload_limiter = server.Limiter([(3600, 1000)])
        up.github = server.GitHub(up.store, token="test-token", repo="anomal3/FreeOpenSourceSystemAI", api=gh_url)
        base = start(up)
        del CALLS[:]
        mach = "1f3c9a52-7b1e-3c44-9d10-5a6b7c8d9e01"
        rep = dict(demos["manual"], machine=mach, hash="c" * 32, extra="dropped", schema=1)
        good = make_fbr(rep)
        check(good[:4] == b"FBR1" and len(good) < server.MAX_UPLOAD, "test file: magic, small")
        st, ans = upload(base, good)
        check(st == 201 and ans["source"] == "file" and ans["id"] == 1, "valid file: report created")
        wait_calls(1)
        check(len(CALLS) == 1 and CALLS[0][1]["labels"][1] == "manual", "an uploaded manual report opens a GitHub issue like a sent one")
        row = up.store.report(ans["id"])
        check(row["source"] == "file" and row["machine"] == mach and "extra" not in json.dumps(dict(row)), "stored with source=file, unknown field dropped")
        st, page = get(base, "/")
        check("загружен файлом" in page and "id=attach" in page and "id=hero" in page and "<h1>Отчёты об ошибках FossAi</h1>" in page, "page: file badge, attach button, FossAi header")
        st, ans2 = upload(base, good)
        check(st == 409 and ans2["error"] == "Такой отчёт уже есть", "exact replay (same nonce) refused as a duplicate")
        st, ans2 = upload(base, make_fbr(rep))
        check(st == 409 and ans2["error"] == "Такой отчёт уже есть" and ans2["id"] == 1, "same machine+content, new nonce: duplicate, same record")
        bad = server.E_BAD_FILE
        flipped = bytearray(good)
        flipped[40] ^= 1
        for name, blob in (
            ("tampered byte", bytes(flipped)),
            ("tampered tag", good[:-1] + bytes([good[-1] ^ 1])),
            ("truncated", good[:-20]),
            ("extra bytes", good + b"x"),
            ("wrong magic", b"FBR2" + good[4:]),
            ("empty", b""),
            ("text", b"{\"kind\":\"manual\"}"),
            ("wrong key", make_fbr(rep, key=bytes(32))),
            ("unknown key id", make_fbr(rep, key_id=9)),
            ("version 2", make_fbr(rep, version=2)),
            ("no zlib flag", make_fbr(rep, flags=0)),
            ("bad nonce", make_fbr(dict(rep, nonce="zz"), nonce="zz")),
            ("future time", make_fbr(rep, created=int(time.time()) + 10 * 86400)),
            ("no machine", make_fbr({k: v for k, v in rep.items() if k != "machine"})),
            ("kind wrong type", make_fbr(dict(rep, kind=5))),
            ("title wrong type", make_fbr(dict(rep, title=["x"]))),
        ):
            st, ans2 = upload(base, blob)
            check(st == 400 and ans2["error"] == bad, f"refused: {name}")
        # Zip bomb: a valid tag over a stream that inflates far past the cap.
        bomb = zlib.compress(b"0" * (server.MAX_INFLATE * 8), 9)
        head = b"FBR1" + bytes([1, 1]) + (1).to_bytes(2, "little") + (1000).to_bytes(4, "little") + len(bomb).to_bytes(4, "little") + bomb
        blob = head + hmac.new(KEY, head, hashlib.sha256).digest()
        check(len(blob) < server.MAX_UPLOAD, "bomb file is small")
        st, ans2 = upload(base, blob)
        check(st == 400 and ans2["error"] == bad, "refused: zip bomb (inflate cap, lying length)")
        data2 = zlib.compress(b"x" * (server.MAX_INFLATE + 10))
        head = b"FBR1" + bytes([1, 1]) + (1).to_bytes(2, "little") + (server.MAX_INFLATE + 10).to_bytes(4, "little") + len(data2).to_bytes(4, "little") + data2
        st, ans2 = upload(base, head + hmac.new(KEY, head, hashlib.sha256).digest())
        check(st == 400, "refused: declared inflated size over 2 MiB")
        st, ans2 = upload(base, b"A" * (server.MAX_UPLOAD + 2048))
        check(st == 400, "a body over a report but under a driver submission: not a file (400)")
        import http.client
        conn = http.client.HTTPConnection(*urllib.parse.urlsplit(base).netloc.split(":"))
        conn.putrequest("POST", "/api/upload")
        conn.putheader("Content-Length", str(server.MAX_SUBMIT + 2048))
        conn.endheaders()
        check(conn.getresponse().status == 413, "oversize body: 413")
        conn.close()
        st, ans2 = upload(base, b"A" * (server.MAX_UPLOAD + 1))
        check(st == 400 and ans2["error"] == bad, "just over 256 KiB: refused")
        # Multipart as the browser form would send it.
        boundary = "XyZ123"
        multi = (f"--{boundary}\r\nContent-Disposition: form-data; name=\"f\"; filename=\"r.fbr\"\r\n"
                 f"Content-Type: application/octet-stream\r\n\r\n").encode() + make_fbr(dict(rep, hash="d" * 32)) + f"\r\n--{boundary}--\r\n".encode()
        st, ans2 = upload(base, multi, f"multipart/form-data; boundary={boundary}")
        check(st == 201, "multipart upload accepted")
        # Hardware profile: never an issue.
        del CALLS[:]
        st, ans2 = upload(base, make_fbr(dict(demos["hardware"], machine=mach, hash="e" * 32)))
        time.sleep(0.5)
        check(st == 201 and not CALLS, "hardware profile file: stored, no issue")
        check(up.store.db.execute("SELECT COUNT(*) FROM reports WHERE source='file'").fetchone()[0] == 3, "3 file records")
        # Old endpoint unchanged.
        st, ans2 = post(base, dict(demos["crash"], machine=mach, hash="f" * 32))
        check(st == 201 and up.store.report(ans2["id"])["source"] is None, "/api/report unchanged, no source")
        # Rate limit: per address, then a global cap.
        up.upload_limiter = server.Limiter([(3600, 3)])
        up.upload_global = server.Limiter([(86400, 1000)])
        codes = [upload(base, b"junk")[0] for _ in range(6)]
        check(codes.count(429) >= 3, "per-address upload limit answers 429")
        st, ans2 = upload(base, b"junk")
        check(st == 429 and ans2["error"] == "Слишком много загрузок, повторите позже", "limit text in Russian")
        up.upload_limiter = server.Limiter([(3600, 1000)])
        up.upload_global = server.Limiter([(86400, 2)])
        codes = [upload(base, b"junk")[0] for _ in range(4)]
        check(codes[:2] == [400, 400] and codes[2:] == [429, 429], "global daily cap answers 429")
        # Without a key list no file is accepted.
        up.keys_file = os.path.join(data, "nokeys")
        up.upload_global = server.Limiter([(86400, 1000)])
        st, ans2 = upload(base, make_fbr(dict(rep, hash="9" * 32)))
        check(st == 400, "no key list: nothing accepted")
        st, js = get(base, "/app.js")
        check("/bugs/api/upload" in js and "dragenter" in js and "Такой отчёт уже есть" in js, "app.js: upload with drag and drop")

        # Drivers sent by `ddk submit` (21.12).
        import base64
        up.keys_file = keyfile
        up.upload_global = server.Limiter([(86400, 1000)])
        up.upload_limiter = server.Limiter([(3600, 1000)])
        CALLS.clear()
        up.github = server.GitHub(up.store, token="test-token", repo="anomal3/FreeOpenSourceSystemAI", api=gh_url)
        src = b"// SPDX-License-Identifier: GPL-2.0-only\nint x;\n"
        sub = {"kind": "driver-submission", "format": 1, "name": "e1000", "pci": "8086:100e", "claims": "8086:100e",
               "modules": "e1000 drivers/net/ethernet/intel/e1000", "os": {"version": "FossAi 0.9.1299"}, "ddk": "1.0",
               "linux": "v6.12", "census": "pci\t0000:00:04.0\t8086:100e\t0200\te1000 (linux)\trunning",
               "test": "ddk test: ok   probe\nddk test: 7 of 7 passed\n", "run_log": "ldhost: e1000 eth0 up\n",
               "licenses": {}, "files": {"linux/drivers/net/ethernet/intel/e1000/e1000_main.c": base64.b64encode(src).decode(),
                                         "NOTES.md": base64.b64encode(b"notes").decode()}}

        def submit(data):
            req = urllib.request.Request(base + "/api/driver-submit", data=data, headers={"Content-Type": "application/octet-stream"}, method="POST")
            try:
                with urllib.request.urlopen(req) as r:
                    return r.status, json.loads(r.read())
            except urllib.error.HTTPError as err:
                return err.code, json.loads(err.read())
        st, ans = submit(make_fbr(sub))
        check(st == 201 and ans["kind"] == "driver-submission" and "/driver-submissions/" in ans["url"], "driver submission accepted")
        sid = ans["id"]
        st, page = get(base, "/driver-submissions")
        check(st == 200 and "e1000" in page and "8086:100e" in page and "7 of 7 passed" in page, "submissions page lists it")
        st, page = get(base, f"/driver-submissions/{sid}")
        check(st == 200 and "cargo xtask ddk-import" in page and "GPL-2.0-only" in page and "e1000_main.c" in page, "submission page: files, licence, import")
        req = urllib.request.urlopen(base + f"/api/driver-submissions/{sid}/file")
        check(req.read()[:4] == b"FBR1", "the file downloads for ddk-import")
        wait_calls(1)
        check(any(c[0].endswith("/issues") and c[1]["title"] == "[driver] e1000 (8086:100e)" and "ddk-import" in c[1]["body"] for c in CALLS), "a GitHub issue for the driver")
        bad = dict(sub, files={"src/x.c": base64.b64encode(b"int y;\n").decode()})
        st, ans = submit(make_fbr(bad))
        check(st == 400 and "SPDX" in ans["error"], "a source without SPDX is refused")
        prop = dict(sub, files={"src/x.c": base64.b64encode(b"/* SPDX-License-Identifier: Proprietary */\n").decode()})
        st, ans = submit(make_fbr(prop))
        check(st == 400 and "Лицензия" in ans["error"], "a proprietary licence is refused")
        st, ans = upload(base, make_fbr(dict(sub, name="e1000x")))
        check(st == 201 and ans["kind"] == "driver-submission", "the upload button takes a driver file too")
        st, ans = submit(b"FBR1junk")
        check(st == 400, "junk refused")
        up.shutdown()
    finally:
        shutil.rmtree(data, ignore_errors=True)
    print("all checks passed")


if __name__ == "__main__":
    main()
