#!/bin/bash
# Server half of tools/update-server/publish.cmd: put the uploaded repository
# (in /var/www/freeos-incoming) live in /var/www/fossai/freeos, which nginx on
# update.fossai.blueboxproduction.ru (18.12) serves as
# https://update.fossai.blueboxproduction.ru/freeos/ and over plain http too.
# FREEOS_LIVE overrides the live directory (the old server had
# /var/www/html/freeos). FREEOS_LINK (23.12, `release.cmd tools`: FREEOS_LIVE is
# .../freeos/tools): the packed programs are hard-linked into that directory too -
# machines before 23.12 look for them next to the index.
#
# Order matters for a machine asking in the middle: images first, the signed
# catalogues and index last, index.sig and index renamed back to back. Every
# file= of the new index must be present with its size and sha256 before the
# index goes live; otherwise nothing changes.
set -euo pipefail
IN=/var/www/freeos-incoming
LIVE=${FREEOS_LIVE:-/var/www/fossai/freeos}
cd "$IN"

if [ -f drivers ] && [ ! -f drivers.sig ]; then
    echo "publish: drivers without drivers.sig" >&2; exit 1
fi
if [ -f components ] && [ ! -f components.sig ]; then
    echo "publish: components without components.sig" >&2; exit 1
fi
# Network components (21.12): every file= of the catalogue must be uploaded
# (or already live) with its size and sha256 before the catalogue goes live.
if [ -f components ]; then
    awk -F= '/^file=/{f=$2} /^size=/{s=$2} /^sha256=/{print f, s, $2}' components | while read -r file size sha; do
        src="$file"; [ -f "$src" ] || src="$LIVE/$file"
        [ -f "$src" ] || { echo "publish: $file named by components was not uploaded" >&2; exit 1; }
        real_size=$(stat -c %s "$src")
        [ "$real_size" = "$size" ] || { echo "publish: $file is $real_size bytes, components says $size" >&2; exit 1; }
        real_sha=$(sha256sum "$src" | cut -d' ' -f1)
        [ "$real_sha" = "$sha" ] || { echo "publish: sha256 of $file differs from components" >&2; exit 1; }
        echo "publish: component $file ok ($size bytes)"
    done
fi
if [ -f index ]; then
    [ -f index.sig ] || { echo "publish: index without index.sig" >&2; exit 1; }
    # Check every [image] record: file, size, sha256.
    awk -F= '/^file=/{f=$2} /^size=/{s=$2} /^sha256=/{print f, s, $2}' index | while read -r file size sha; do
        [ -f "$file" ] || { echo "publish: $file named by the index was not uploaded" >&2; exit 1; }
        real_size=$(stat -c %s "$file")
        [ "$real_size" = "$size" ] || { echo "publish: $file is $real_size bytes, the index says $size" >&2; exit 1; }
        real_sha=$(sha256sum "$file" | cut -d' ' -f1)
        [ "$real_sha" = "$sha" ] || { echo "publish: sha256 of $file differs from the index" >&2; exit 1; }
        echo "publish: $file ok ($size bytes)"
    done
fi

install -d -m 755 "$LIVE"
# Packages and images first (.fzc - the packed network components, 21.12).
for f in *.fpk *.fzc; do
    [ -e "$f" ] || continue
    install -m 644 "$f" "$LIVE/.$f.part" && mv -f "$LIVE/.$f.part" "$LIVE/$f"
done
if [ -n "${FREEOS_LINK:-}" ]; then
    for f in "$LIVE"/*.fzc; do
        [ -e "$f" ] || continue
        ln -f "$f" "$FREEOS_LINK/$(basename "$f")"
    done
fi
# The driver catalogue: drivers.sig, then drivers (a client reads drivers first).
if [ -f drivers ]; then
    install -m 644 drivers.sig "$LIVE/.drivers.sig.part"
    install -m 644 drivers "$LIVE/.drivers.part"
    mv -f "$LIVE/.drivers.sig.part" "$LIVE/drivers.sig"
    mv -f "$LIVE/.drivers.part" "$LIVE/drivers"
    echo "publish: drivers catalogue updated"
fi
# The component catalogue (21.12): components.sig, then components.
if [ -f components ]; then
    install -m 644 components.sig "$LIVE/.components.sig.part"
    install -m 644 components "$LIVE/.components.part"
    mv -f "$LIVE/.components.sig.part" "$LIVE/components.sig"
    mv -f "$LIVE/.components.part" "$LIVE/components"
    echo "publish: components catalogue updated"
    # Packed components the catalogue no longer names go away.
    keep=$(sed -n 's/^file=//p' "$LIVE/components" | sort -u || true)
    for f in "$LIVE"/*.fzc; do
        [ -e "$f" ] || continue
        echo "$keep" | grep -qxF "$(basename "$f")" || { rm -f "$f"; echo "publish: removed old $(basename "$f")"; }
    done
fi
# The index last; the previous one is kept as index.prev for a quick rollback.
if [ -f index ]; then
    [ -f "$LIVE/index" ] && cp -f "$LIVE/index" "$LIVE/index.prev" && cp -f "$LIVE/index.sig" "$LIVE/index.sig.prev" || true
    install -m 644 index.sig "$LIVE/.index.sig.part"
    install -m 644 index "$LIVE/.index.part"
    mv -f "$LIVE/.index.sig.part" "$LIVE/index.sig"
    mv -f "$LIVE/.index.part" "$LIVE/index"
    echo "publish: index updated:"
    grep -E '^(version|arch|file)=' "$LIVE/index" | paste -sd' ' -
    # Images no index (current or previous) names any more go away.
    # `|| true`: on the first publish there is no index.prev, cat fails and
    # pipefail + set -e ended the script here (30.11), before the cleanup.
    keep=$(cat "$LIVE/index" "$LIVE/index.prev" 2>/dev/null | sed -n 's/^file=//p' | sort -u || true)
    for f in "$LIVE"/freeos-*.fpk; do
        [ -e "$f" ] || continue
        echo "$keep" | grep -qxF "$(basename "$f")" || { rm -f "$f"; echo "publish: removed old $(basename "$f")"; }
    done
fi
rm -rf "${IN:?}"/*
ls -la "$LIVE"
