#!/usr/bin/env python3
# Copyright (C) 2026 Виталий Ардашов, Роман Кощеев
# Этот файл является частью FreeOpenSourceSystemAI.
# Программа распространяется на условиях GNU General Public License v3.
"""Offline check of server.py: pages, demo reports and the GitHub forwarding
against a mock GitHub API on localhost (no network, no token).

    python3 -I tools/bugtracker/test_server.py

Exits non-zero on the first failed check.
"""

import json
import os
import shutil
import sys
import tempfile
import threading
import time
import urllib.error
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
        check("Демо-пример" not in page and "1</b> машина" in page, "a real report hides the demos; 1 machine")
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
        check(st == 200 and "2</b> машины" in page and page.count("class='card") == 7, "list: 7 cards, 2 machines")
        st, page = get(base, "/?kind=panic")
        check(page.count("class='card") == 3 and "3 раза в группе" in page, "panic tab and group counter")
        st, page = get(base, "/g/" + a1["group"])
        check(st == 200 and page.count("class='card") == 3, "group page")
        st, js = get(base, "/api/health")
        check(json.loads(js)["github"] is True, "health says github on")
        srv.shutdown()
    finally:
        shutil.rmtree(data, ignore_errors=True)
    print("all checks passed")


if __name__ == "__main__":
    main()
