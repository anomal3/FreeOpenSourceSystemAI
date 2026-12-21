#!/bin/sh
# Исходники mozjs_sys (SpiderMonkey для Servo) с ОС freeos:
# build/servo/mozjs_sys-<версия> = крейт с crates.io (хеш сверяется) + freeos.patch.
# Каталог — git с исходным состоянием в первом коммите: новые правки снимаются
#   cd build/servo/mozjs_sys-<версия> && git diff > ../../../ports/servo/mozjs/freeos.patch
#
# Запуск — в контейнере fossai-builder (его зовёт build-jsprobe.sh) или в любом
# sh с curl, tar, git, sha256sum.
#
# Версия — первым аргументом (по умолчанию 153.6.0-1 — jsprobe). OBSOS на
# Servo 0.9 (21.12.2026) берёт 153.8.0-0: тот же freeos.patch ложится без
# правок.
set -e
VERSION=${1:-153.6.0-1}
# SHA-256 крейтов с static.crates.io.
case $VERSION in
    153.6.0-1) SHA256=199dc451e15dc64f4c879abccb1c9956504dfebdc9f2ab0ecded313d481c949a ;; # 07.11.2026
    153.8.0-0) SHA256=c908d60b1ec57e192d370d84f91778e0c7b13b01d59b89e3defa3097d11e37f7 ;; # 21.12.2026
    *) echo "mozjs: нет хеша для $VERSION (дописать в prepare.sh)"; exit 1 ;;
esac
W=${W:-/work}
DIR=$W/build/servo
SRC=$DIR/mozjs_sys-$VERSION

[ -d "$SRC" ] && { echo "mozjs: $SRC уже есть"; exit 0; }
mkdir -p "$DIR"
CRATE=$DIR/mozjs_sys-$VERSION.crate
[ -f "$CRATE" ] || curl -sSfL -o "$CRATE" "https://static.crates.io/crates/mozjs_sys/mozjs_sys-$VERSION.crate"
echo "$SHA256  $CRATE" | sha256sum -c -
tar -xzf "$CRATE" -C "$DIR"
cd "$SRC"
git init -q
git add -A
git -c user.name=fossai -c user.email=fossai@localhost commit -qm "mozjs_sys $VERSION (crates.io)"
git apply --whitespace=nowarn "$W/ports/servo/mozjs/freeos.patch"
echo "mozjs: $SRC готов (freeos.patch наложен)"
