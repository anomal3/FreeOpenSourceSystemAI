#!/bin/bash
# Install or update the FreeOS bug tracker and the /freeos/ + /bugs/ prefixes of
# game.blueboxproduction.ru. Runs ON the server, from the directory deploy.cmd
# copied the files into. Idempotent: a second run only refreshes the files.
#
# The nginx site belongs to the BlueBox site; this script only adds one
# `include` line to each of its two server blocks, keeps a dated backup of the
# file and puts it back if `nginx -t` fails.
set -euo pipefail
cd "$(dirname "$0")"

SITE=/etc/nginx/sites-available/game.blueboxproduction.ru.conf
STAMP=$(date +%Y%m%d-%H%M%S)

# Service user and files.
id freeos-bugs >/dev/null 2>&1 || useradd --system --no-create-home --shell /usr/sbin/nologin freeos-bugs
install -d -m 755 /opt/freeos-bugs
install -m 644 server.py /opt/freeos-bugs/server.py
# Demo reports (shown while no real report came): the directory mirrors the
# repository's tools/bugtracker/demo; no directory there = no demos here.
rm -rf /opt/freeos-bugs/demo
if [ -d demo ] && ls demo/*.json >/dev/null 2>&1; then
    install -d -m 755 /opt/freeos-bugs/demo
    install -m 644 demo/*.json /opt/freeos-bugs/demo/
fi
install -m 644 freeos-bugs.service /etc/systemd/system/freeos-bugs.service
install -d -m 750 -o freeos-bugs -g freeos-bugs /var/lib/freeos-bugs
# The update repository's directory (already there since 26.09) and a staging
# directory outside the web root for publish.cmd.
install -d -m 755 /var/www/html/freeos /var/www/freeos-incoming
systemctl daemon-reload
systemctl enable freeos-bugs >/dev/null
systemctl restart freeos-bugs

# nginx: snippets, then one include per server block (443 first, then 80).
cp "$SITE" "/root/nginx-backup-game.blueboxproduction.ru.conf.$STAMP"
install -m 644 nginx-freeos-https.conf /etc/nginx/snippets/freeos-https.conf
install -m 644 nginx-freeos-http.conf /etc/nginx/snippets/freeos-http.conf
if ! grep -q "snippets/freeos-https.conf" "$SITE"; then
    awk '
        /server_name game\.blueboxproduction\.ru/ && !done443 { print; print "    include snippets/freeos-https.conf;"; done443=1; next }
        /server_name game\.blueboxproduction\.ru/ && done443 && !done80 { print; print "    include snippets/freeos-http.conf;"; done80=1; next }
        { print }
    ' "$SITE" > "$SITE.new"
    mv "$SITE.new" "$SITE"
fi
if nginx -t 2>/tmp/freeos-nginx-test.log; then
    systemctl reload nginx
    echo "nginx: reloaded (backup /root/nginx-backup-game.blueboxproduction.ru.conf.$STAMP)"
else
    cat /tmp/freeos-nginx-test.log
    cp "/root/nginx-backup-game.blueboxproduction.ru.conf.$STAMP" "$SITE"
    rm -f /etc/nginx/snippets/freeos-https.conf /etc/nginx/snippets/freeos-http.conf
    echo "nginx -t failed: the site file is restored, nothing reloaded" >&2
    exit 1
fi

sleep 1
systemctl is-active freeos-bugs
curl -s http://127.0.0.1:5290/api/health; echo
journalctl -u freeos-bugs -n 1 --no-pager -o cat
