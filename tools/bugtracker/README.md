# FreeOS bug tracker and update server

Both live on the server behind `game.blueboxproduction.ru` (the BlueBox site;
FreeOS only adds two path prefixes to it through `snippets/freeos-*.conf`).

| URL | What |
|---|---|
| `https://game.blueboxproduction.ru/freeos/` | update repository: `index`, `index.sig`, `freeos-<ver>-<arch>.fpk`, `drivers`, `drivers.sig`, driver packages. Also over plain HTTP, and on the bare server address for machines with an old `/etc/update.cfg`. Files: `/var/www/html/freeos`. |
| `https://game.blueboxproduction.ru/bugs/` | open list of reports, grouped by signature; `/bugs/g/<group>`, `/bugs/r/<id>`, `/bugs/r/<id>/dump` |
| `POST /bugs/api/report` | JSON from `/bin/bugreport` (also over plain HTTP). Max 512 KiB, 6 per minute and 40 per hour per address, 5000 per day overall. |

| `POST /bugs/api/upload` | A signed `.fbr` report file (raw body, or the first file of multipart). Max 256 KiB, 2 MiB inflated; 20 per hour and 100 per day per address, 500 per day overall; answers JSON with a Russian `error`. |

## Bug tracker

`server.py` — Python 3 standard library only (http.server + sqlite3).
systemd unit `freeos-bugs` (user `freeos-bugs`), `127.0.0.1:5290`, data in
`/var/lib/freeos-bugs` (`bugs.db`, `dumps/`). Client addresses are used for the
rate limit in memory and never stored; MAC/IP/e-mail/home paths still found in
a report are masked, keys named serial/uuid/asset/user/hostname are dropped.

Deploy or update from the PC: `tools\bugtracker\deploy.cmd` (copies the files,
runs `install.sh` on the server: backup of the nginx site in
`/root/nginx-backup-game.blueboxproduction.ru.conf.<date>`, `nginx -t`, reload,
rollback on failure).

Report body (`schema` 1):

```json
{"schema":1,"kind":"hardware|crash|panic|manual","install":"<random hex>",
 "os":{"version":"","build":"","edition":"","arch":""},
 "title":"one line, the grouping key","text":"details",
 "hardware":{},"components":[],"dump":"text","log":"optional journal lines"}
```

Pages (30.11): the list is a grid of cards (kind badge, date, OS version and
build, CPU/GPU/RAM/board, the reason line, group counter, GitHub link), tabs by
kind, "shared statistics: N machines" (distinct anonymous install ids, plus
hardware profiles without one). A report page has the sections "Что
случилось" (reason/location/code, dump with the long part folded), "Система",
"Оборудование" (PCI table with vendor:device, USB, disks), "Журнал" (the
kernel log part of a panic dump or the `log` field). `/api/stats`,
`/api/health` (`github`: token present, `demo`: demo reports loaded).

Demo reports: `demo/*.json` (one per kind, `"demo": true`) are shown with the
badge "Демо-пример" while the tracker has no real report; they live only in
memory, are never stored or sent to GitHub, and are always reachable as
`/bugs/r/demo-<kind>`. To remove them: delete `tools/bugtracker/demo` and run
`deploy.cmd` (install.sh mirrors the directory), or put `FREEOS_BUGS_DEMO=off`
into `/etc/freeos-bugs.env`.

### GitHub issues

`GITHUB_TOKEN=...` (and optionally `GITHUB_REPO=owner/name`, default
`anomal3/FreeOpenSourceSystemAI`) in `/etc/freeos-bugs.env` (root, mode 600),
then `systemctl restart freeos-bugs`; `/bugs/api/health` then says
`"github": true`. Token: a fine-grained personal access token for that one
repository with "Issues: Read and write" (labels `bugreport` + kind are created
with the issue when the token may; otherwise the issue is opened without them).
The token must never be in the OS image or in this repository.

- crash, panic, manual: a new group opens an issue (`[panic] <title>`, facts,
  text, last 80 lines of the kernel log, link to the report and the dump);
- the same signature again: no new issue, a comment "повторилась ещё N раз" in
  that issue, at most one per group per hour (repeats in between are counted
  in the next comment; a sweep every 10 minutes posts them);
- hardware: never an issue, only the machine counter;
- limits: 10 issues/hour and 40/day, 30 comments/hour; on 403/429 from GitHub
  the forwarding pauses (Retry-After or 15 min); a group that hit the limit
  gets its issue with its next report;
- without a token every report stays in the tracker and the journal says
  `github: off (no GITHUB_TOKEN ...)`.

Offline check (mock GitHub on localhost, no token, no network):
`python3 -I tools/bugtracker/test_server.py`.

## Publishing an update

```
cargo xtask repo -r                 :: builds and signs build\repo on the PC
tools\update-server\publish.cmd     :: uploads and makes it live
```

The signing key stays on the PC (`build\keys`, git-ignored). `publish-swap.sh`
checks the size and sha256 of every image the index names before the index
goes live, keeps the previous one as `index.prev`/`index.sig.prev`, and removes
images no index names any more. Rollback: on the server
`cd /var/www/html/freeos && cp index.prev index && cp index.sig.prev index.sig`.

## Report files (.fbr, 07.12)

`bugreport save` (Settings -> Privacy -> "Сохранить отчёт в файл") writes the same report that is sent, as
`FossAi-report-<machine8>-<YYYYMMDD-HHMM>.fbr` on the Desktop, for machines without a network. The person
attaches it on the page ("Прикрепить отчёт") from any computer; `POST /api/upload` checks it and the report
goes the usual way (dedup, group, GitHub issue), marked `source='file'` ("загружен файлом").

Format: `FBR1` | version u8 (1) | flags u8 (bit 0 = zlib) | key id u16 LE | inflated length u32 LE |
packed length u32 LE | zlib(JSON) | HMAC-SHA256 (32 bytes) over everything before it. The JSON is the client's
report plus `nonce` (32 hex) and `created` (unix time); a nonce is accepted once, the same (machine, content
hash) is a duplicate.

Key: `cargo xtask` makes `build/keys/report-entropy` (git-ignored), derives the 32-byte key into
`build/keys/report-hmac.bin` (compiled into `/bin/bugreport` with `include_bytes!`, see `user-progs/build.rs`)
and `build/keys/report-hmac.hex` (one line `1:<64 hex>`). The server reads `FREEOS_BUGS_KEYS` (default
`/etc/freeos-bugs.keys`, root:freeos-bugs 0640), one `<key id>:<hex>` per line, loaded on each upload.
Install or add a key: `scp build\keys\report-hmac.hex root@server:/etc/freeos-bugs.keys` (first time), later
releases with a new key: append its line with a new id. Rotation: the client's `REPORT_KEY_ID` and the line
go together; keep old lines so files from old versions are still accepted. Never print or commit the key.
