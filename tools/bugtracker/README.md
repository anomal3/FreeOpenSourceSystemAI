# FreeOS bug tracker and update server

Both live on the server behind `game.blueboxproduction.ru` (the BlueBox site;
FreeOS only adds two path prefixes to it through `snippets/freeos-*.conf`).

| URL | What |
|---|---|
| `https://game.blueboxproduction.ru/freeos/` | update repository: `index`, `index.sig`, `freeos-<ver>-<arch>.fpk`, `drivers`, `drivers.sig`, driver packages. Also over plain HTTP, and on the bare server address for machines with an old `/etc/update.cfg`. Files: `/var/www/html/freeos`. |
| `https://game.blueboxproduction.ru/bugs/` | open list of reports, grouped by signature; `/bugs/g/<group>`, `/bugs/r/<id>`, `/bugs/r/<id>/dump` |
| `POST /bugs/api/report` | JSON from `/bin/bugreport` (also over plain HTTP). Max 512 KiB, 6 per minute and 40 per hour per address, 5000 per day overall. |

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
 "hardware":{},"components":[],"dump":"text"}
```

GitHub issues for new groups: put `GITHUB_TOKEN=...` (and optionally
`GITHUB_REPO=owner/name`) into `/etc/freeos-bugs.env` (mode 600) on the server
and `systemctl restart freeos-bugs`. TODO: not enabled - no token was given; the
token must never be in the OS image or in this repository.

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
