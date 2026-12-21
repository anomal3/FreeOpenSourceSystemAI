#!/bin/sh
# Собрать OBSOS (браузер на Servo 0.9, с 21.12.2026; до того 0.8) и servoprobe под <арх>-unknown-freeos.
#
# Исходники OBSOS — отдельный проект (git https://github.com/anomal3/OBSOS,
# MIT OR Apache-2.0, крейт obsos-fossai). С 26.11.2026 на ПК Романа это
# F:\ObsosBrowser, с 21.12 — J:\ObsosBrowser, и берётся его РАБОЧЕЕ ДЕРЕВО (незакоммиченные правки
# тоже): ports/servo/snapshot-obsos.ps1 копирует его в build/obsos-src
# (= /work/build/obsos-src здесь) и пишет .obsos-source — из чего снимок.
# ports/servo/OBSOS_REV — коммит, поверх которого лежит рабочее дерево.
#
#   powershell -File ports\servo\snapshot-obsos.ps1
#   docker run --rm -v <проект>:/work -v fossai-servo:/cache \
#       -v fossai-cargo-registry:/opt/cargo/registry \
#       fossai-builder sh /work/ports/servo/builder/build-servoprobe.sh x86_64 [check]
#
# Другой источник — `-e OBSOS=/obsos -v <OBSOS>:/obsos` (git-клон, пишется
# vendor/). Второй аргумент `check` — только `cargo check`. Готовые
# программы — build/linux/servo-browser-<арх> (в пакете
# /opt/obsos/bin/obsos) и build/linux/servoprobe-<арх>.
set -e
ARCH=${1:-x86_64}
MODE=${2:-build}
OBSOS=${OBSOS:-/work/build/obsos-src}
[ -f "$OBSOS/obsos-fossai/Cargo.toml" ] || { echo "нет OBSOS в $OBSOS: снимок ports/servo/snapshot-obsos.ps1 или -e OBSOS=/obsos -v <OBSOS>:/obsos"; exit 1; }
WANT=$(head -c 40 /work/ports/servo/OBSOS_REV | tr -d ' \r\n')
if [ -f "$OBSOS/.obsos-source" ]; then
    sed -n '1,5p' "$OBSOS/.obsos-source"
    HAVE=$(sed -n 's/^head: //p' "$OBSOS/.obsos-source" | tr -d '\r')
else
    HAVE=$(git -C "$OBSOS" rev-parse HEAD 2>/dev/null || echo "?")
fi
[ "$HAVE" = "$WANT" ] || echo "ВНИМАНИЕ: OBSOS на $HAVE, а закреплён $WANT (ports/servo/OBSOS_REV)"
# Правки OBSOS в крейтах Servo (vendor/) — хостом, до окружения FreeOS.
# Компоновщик хоста `cc` — clang образа (как в freeos-env.sh, тот ещё не подключён).
mkdir -p /opt/freeos/bin
ln -sf "$(command -v clang)" /opt/freeos/bin/cc
ln -sf "$(command -v clang++)" /opt/freeos/bin/c++
(cd "$OBSOS" && PATH=/opt/freeos/bin:$PATH RUSTUP_TOOLCHAIN=nightly-2026-08-11 cargo xtask vendor)
. /work/ports/servo/builder/freeos-env.sh "$ARCH"
export CARGO_TARGET_DIR=/cache/target-servo
. /work/ports/servo/builder/servo-env.sh

# SpiderMonkey — как у jsprobe (build-jsprobe.sh): копия mozjs_sys с ОС freeos.
# Версия — из Cargo.lock OBSOS (Servo 0.9: 153.8.0-0, Servo 0.8: 153.6.0-1).
MOZJS_VERSION=$(grep -A1 '^name = "mozjs_sys"' "$OBSOS/Cargo.lock" | sed -n 's/^version = "\(.*\)"/\1/p' | tr -d '\r' | head -1)
MOZJS_SYS=mozjs_sys-$MOZJS_VERSION
sh /work/ports/servo/mozjs/prepare.sh "$MOZJS_VERSION"
mkdir -p /cache/src
(cd /work/build/servo && tar --exclude=.git -cf - "$MOZJS_SYS") | (cd /cache/src && tar -xmf - --keep-newer-files 2>/dev/null || true)
echo "mozjs_sys = { path = \"/cache/src/$MOZJS_SYS\" }" >> /tmp/patches.toml
export MOZJS_FROM_SOURCE=1
# libc++ для mozjs_sys — его build.rs знает freeos (freeos.patch); общий
# CXXSTDLIB=c++ сломал бы хостовый C++ (glslopt у webrender).
export PKG_CONFIG_PATH=$TARGET_PKG_CONFIG_PATH PKG_CONFIG_LIBDIR=$TARGET_PKG_CONFIG_PATH
SR=$FREEOS_SYSROOT/$ARCH
case $ARCH in
    x86_64) CLANG_TRIPLE="x86_64-unknown-linux-elf -U__linux__ -U__linux -Ulinux -U__gnu_linux__ -U__unix__ -U__unix -Uunix" ;;
    *) CLANG_TRIPLE="$ARCH-unknown-none-elf" ;;
esac
eval "export BINDGEN_EXTRA_CLANG_ARGS_$KEY=\"--target=$CLANG_TRIPLE -D__freeos__=1 -D__FreeOS__=1 -D_POSIX_THREADS=1 -D_POSIX_MONOTONIC_CLOCK=200112L -D_GNU_SOURCE=1 -nostdlibinc -nostdinc++ -isystem $SR/include/c++/v1 -isystem $SR/include\""
# Правки в крейтах самого Servo (gaol, шрифты, servo-script, -net, -paint,
# -storage) — в репозитории OBSOS ([patch.crates-io] его Cargo.toml, vendor/).
# stylo и привязки скриптов генерируют код на python хоста.
export PYTHON3=python3

cd "$OBSOS"
# getrandom 0.3.4 (rand 0.9 у str0m/dimpl/sctp-proto — звонки obsos-media,
# ветка feat/freeos-webrtc): в общих подменах xtask его нет. Как у Vita —
# getentropy(), та же правка, что like_os в ports/craft/builder/patch-craft-crates.sh.
if grep -B1 '^version = "0.3.4"' Cargo.lock | grep -q '^name = "getrandom"'; then
    GR=/cache/src/getrandom-0.3.4
    if ! grep -rqs 'target_os = "freeos"' "$GR/src"; then
        rm -rf "$GR"; mkdir -p /cache/src
        curl -sSfL https://static.crates.io/crates/getrandom/getrandom-0.3.4.crate | tar -xz -C /cache/src
        find "$GR" \( -name '*.rs' -o -name Cargo.toml \) -exec \
            sed -i 's/target_os = "vita"/target_os = "vita", target_os = "freeos"/g' {} +
        grep -rqs 'target_os = "freeos"' "$GR/src" || { echo "getrandom 0.3.4: правка не легла"; exit 1; }
    fi
    echo "getrandom-0-3-4 = { path = \"$GR\", package = \"getrandom\" }" >> /tmp/patches.toml
    echo "getrandom 0.3.4: как vita (getentropy)"
fi
# Cargo.lock OBSOS собран для Windows/Linux: там libc/mio новее наших копий с
# правками FreeOS (patches.toml), и подмены остались бы неиспользованными
# (26.11.2026: libc 0.2.191 вместо 0.2.189 — нет clock_t/wchar_t у freeos).
# Свой Cargo.lock в кеше (resolver.lockfile-path): копия OBSOS с версиями
# подмен; репозиторий OBSOS не меняется. mio раньше libc — новый mio требует
# libc ≥ 0.2.190.
mkdir -p /cache/obsos-lock-$ARCH
LOCK=/cache/obsos-lock-$ARCH/Cargo.lock
cp -f "$OBSOS/Cargo.lock" "$LOCK"
LOCKCFG="resolver.lockfile-path=\"$LOCK\""
# [[patch.unused]] появляются в lock только после первого прохода cargo
# (в копии из OBSOS их нет — без этого цикл ниже ничего не делал, 26.11.2026).
cargo metadata -q --format-version 1 --config "$LOCKCFG" --config /tmp/patches.toml >/dev/null 2>&1 || true
for pass in 1 2; do
    awk '/^\[\[patch.unused\]\]/{u=1;next} u&&/^name = /{n=$3} u&&/^version = /{print n, $3; u=0}' "$LOCK" | tr -d '"\r' |
    while read -r name version; do
        cargo update -q --config "$LOCKCFG" --config /tmp/patches.toml -p "$name" --precise "$version" 2>/dev/null || true
    done
done
if grep -q '^\[\[patch.unused\]\]' "$LOCK"; then
    echo "подмены не встали в Cargo.lock:"; grep -A2 '^\[\[patch.unused\]\]' "$LOCK"; exit 1
fi
if [ "$MODE" = check ]; then
    cargo check --release -p obsos-fossai -Zbuild-std=std,panic_abort -Zjson-target-spec \
        --target "$FREEOS_TARGET_SPEC" --config /tmp/patches.toml --config "$LOCKCFG" 2>&1 | tee /cache/servo-check-$ARCH.txt
    exit 0
fi
freeos_build "$OBSOS" -p obsos-fossai --config "$LOCKCFG"
mkdir -p /work/build/linux
cp -f "$CARGO_TARGET_DIR/$TRIPLE/release/servoprobe" "/work/build/linux/servoprobe-$ARCH"
# OBSOS на столе FossAi (obsos-fossai/src/bin/browser.rs) — /opt/obsos/bin/obsos.
cp -f "$CARGO_TARGET_DIR/$TRIPLE/release/browser" "/work/build/linux/servo-browser-$ARCH"
# Версии для пакета (xtask package.rs `obsos_version`, 21.12.2026): OBSOS — из
# [workspace.package] его Cargo.toml, Servo — закреплённая там же `servo = "=X"`.
{
    echo "obsos=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)".*/\1/p' "$OBSOS/Cargo.toml" | tr -d '\r' | head -1)"
    echo "servo=$(sed -n 's/^servo = { version = "=\([^"]*\)".*/\1/p' "$OBSOS/Cargo.toml" | tr -d '\r' | head -1)"
    echo "head=$HAVE"
} > "/work/build/linux/servo-browser-$ARCH.version"
cat "/work/build/linux/servo-browser-$ARCH.version"
ls -la "/work/build/linux/servoprobe-$ARCH" "/work/build/linux/servo-browser-$ARCH"
