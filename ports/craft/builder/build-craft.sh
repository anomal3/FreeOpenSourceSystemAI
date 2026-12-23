#!/bin/sh
# Приложение Craft (GridCraft, WordCraft, PdfCraft, MailCraft) под
# <арх>-unknown-freeos — НАТИВНО, без слоя Linux. В контейнере fossai-builder:
#
#   docker run --rm -v <проект>:/work -v fossai-craft:/cache \
#       -v fossai-cargo-registry:/opt/cargo/registry \
#       fossai-builder sh /work/ports/craft/builder/build-craft.sh gridcraft [x86_64] [check]
#
# Берёт исходник выпуска (тег из ports/craft/versions.toml или $CRAFT_TAG) с
# GitHub — без форка: клон в /cache/craft/<app>-<тег>, правки FreeOS
# ports/craft/<app>/*.patch (`git apply`), подмены крейтов через --config:
#   eframe  → ports/craft/host/eframe  (окно FreeOS, egui рисует процессор)
#   rfd     → ports/craft/host/rfd     (выбор файла — своё окно на egui)
#   arboard → ports/craft/host/arboard (буфер обмена SYS_CLIPBOARD)
#   winit   → ports/craft/host/winit   (пустая заглушка)
# Готовая программа — build/linux/<app>-<арх>, рядом <app>-<арх>.version.
set -e
APP=${1:?app}
ARCH=${2:-x86_64}
MODE=${3:-build}
# dash не передаёт аргументы в `.` — freeos-env.sh читает $1 этого скрипта.
set -- "$ARCH"
. /work/ports/servo/builder/freeos-env.sh "$ARCH"
# Общий каталог сборки для всех четырёх: зависимости (egui, image, ring…)
# собираются один раз.
export CARGO_TARGET_DIR=/cache/target-craft

# Поля приложения из versions.toml: field <имя>.
field() {
    awk -v app="[$APP]" -v key="$1" '
        /^\[/ { inside = ($0 == app) }
        inside && $1 == key { sub(/^[^=]*= *"/, ""); sub(/".*$/, ""); print; exit }
    ' /work/ports/craft/versions.toml
}
REPO=$(field repo)
TAG=${CRAFT_TAG:-$(field tag)}
BIN=$(field bin)
PKG=$(field cargo_package)
[ -n "$REPO" ] && [ -n "$TAG" ] || { echo "build-craft: нет $APP в versions.toml"; exit 1; }
echo "build-craft: $APP $TAG ($REPO), $ARCH"

# Исходник выпуска: неглубокий клон тега; повторная сборка — сброс правок.
SRC=/cache/craft/$APP-$TAG
if [ ! -d "$SRC/.git" ]; then
    rm -rf "$SRC"
    mkdir -p /cache/craft
    git clone -q --depth 1 --branch "$TAG" "https://github.com/$REPO.git" "$SRC"
fi
cd "$SRC"
git -c safe.directory='*' reset -q --hard
git -c safe.directory='*' clean -qfdx -e target
for p in /work/ports/craft/common/*.patch /work/ports/craft/$APP/*.patch; do
    [ -f "$p" ] || continue
    echo "build-craft: patch $(basename "$p")"
    git -c safe.directory='*' apply --whitespace=nowarn "$p"
done
# Правки, которые проще скриптом (Cargo.toml всех членов и т. п.).
[ -f /work/ports/craft/$APP/patch.sh ] && . /work/ports/craft/$APP/patch.sh

# Общие шрифты документов лежат в пакете WordCraft (versions.toml, `fonts`).
grep -rl --include='*.rs' '"/usr/local/share/fonts' crates apps 2>/dev/null | xargs -r sed -i \
    -e 's#"/usr/share/fonts", "/usr/local/share/fonts"#"/usr/share/fonts", "/usr/local/share/fonts", "/opt/wordcraft/fonts"#g'

# Замки файлов: flock() в libc FreeOS есть, но std считает FreeOS системой без
# `File::lock` (списки ОС в sys/fs/unix.rs), и программы не могли запереть ни
# настройки, ни копии восстановления. Правка - в своей копии std и подмен:
# каталог проекта xtask может пересоздать посреди долгой сборки.
STD=/cache/src/std-craft
SUM=$(cat /work/build/rust-std/src.stamp)-flock2
if [ "$(cat $STD/.stamp 2>/dev/null)" != "$SUM" ]; then
    rm -rf $STD
    cp -r /work/build/rust-std/src $STD
    perl -0pi -e 's/(\n +)(target_os = "fuchsia",\n +target_os = "hurd",\n +target_os = "linux",\n +target_os = "netbsd",\n +target_os = "openbsd",\n +target_os = "cygwin",)/$1target_os = "freeos",$1$2/g' $STD/library/std/src/sys/fs/unix.rs
    [ "$(grep -A1 'target_os = "freeos",$' $STD/library/std/src/sys/fs/unix.rs | grep -c fuchsia)" = 5 ] || { echo "build-craft: замки файлов в std не легли"; exit 1; }
    echo "$SUM" > $STD/.stamp
fi
export __CARGO_TESTS_ONLY_SRC_ROOT=$STD/library
sed -i "s#/work/build/rust-std/src#$STD#g" /tmp/patches.toml

# Крейты экосистемы с веткой FreeOS, которых нет в общих подменах xtask
# (patch-craft-crates.sh: getrandom 0.3 и др.).
. /work/ports/craft/builder/patch-craft-crates.sh
# C/C++ крейтов (ring, zstd, libz…) — как у Servo: libc++, -D_DEFAULT_SOURCE.
eval "export CXXSTDLIB_$KEY=c++"
export RUSTFLAGS="$RUSTFLAGS -C link-arg=-lc++ -C link-arg=-lc++abi -C link-arg=-lunwind"
CFLAGS_T=-D_DEFAULT_SOURCE
[ "$ARCH" = aarch64 ] && CFLAGS_T="$CFLAGS_T -DOPENSSL_STATIC_ARMCAP"
eval "export CFLAGS_$KEY=\"$CFLAGS_T\""
export LIBZ_SYS_STATIC=1

# libc FreeOS (build/rust-std/src/libc, 0.2.189) — копия с версией 0.2.999:
# Cargo.lock приложений держит libc новее (0.2.190), и подмена с меньшей
# версией молча не применялась бы (`^0.2.190` её не принимает). Копия
# обновляется, только когда исходник новее — иначе cargo пересобирал бы
# всё, что стоит на libc.
LIBC_SRC=$STD/libc
LIBC_DST=/cache/src/libc-craft-999
if [ ! -f $LIBC_DST/.stamp ] || [ -n "$(find $LIBC_SRC -type f -newer $LIBC_DST/.stamp | head -1)" ]; then
    rm -rf $LIBC_DST
    mkdir -p /cache/src
    cp -r $LIBC_SRC $LIBC_DST
    sed -i '0,/^version = /s/^version = .*/version = "0.2.999"/' $LIBC_DST/Cargo.toml
    touch $LIBC_DST/.stamp
fi
# Вторым ключом: прежняя строка `libc` (0.2.189) нужна самому std (-Zbuild-std).
echo "libc-0-2-999 = { path = \"$LIBC_DST\", package = \"libc\" }" >> /tmp/patches.toml

H=/work/ports/craft/host
# rfd: приложения держат разные выпуски (0.17, 0.18) с одним API — подмена с
# чужой версией молча не применилась бы. Копия нашего с версией из Cargo.lock.
RFD=$H/rfd
WANT=$(awk '$0 == "name = \"rfd\"" { getline; gsub(/version = |"/, ""); print; exit }' Cargo.lock)
if [ -n "$WANT" ] && ! grep -q "^version = \"$WANT\"" $H/rfd/Cargo.toml; then
    RFD=/cache/src/rfd-$WANT
    rm -rf "$RFD"
    mkdir -p /cache/src
    cp -r $H/rfd "$RFD"
    sed -i -e "0,/^version = /s/^version = .*/version = \"$WANT\"/" -e "s#\"\.\./#\"$H/#g" "$RFD/Cargo.toml"
fi
cat >> /tmp/patches.toml <<EOF
eframe = { path = "$H/eframe" }
rfd = { path = "$RFD" }
arboard = { path = "$H/arboard" }
cap-primitives = { path = "$H/cap-primitives" }
winit = { path = "$H/winit" }
EOF
# craft-libs — общие крейты авторов (с 12.2026 у всех программ): копия ревизии
# из Cargo.toml программы с нашими правками, подмена каждого её крейта.
LIBS_REV=$(sed -n 's#.*"https://github.com/storytold/craft-libs".*rev = "\([0-9a-f]*\)".*#\1#p' Cargo.toml | head -1)
if [ -n "$LIBS_REV" ]; then
    LIBS=/cache/src/craft-libs-$LIBS_REV
    if [ ! -d "$LIBS/.git" ]; then
        rm -rf "$LIBS"
        git clone -q --no-checkout https://github.com/storytold/craft-libs.git "$LIBS"
        git -c safe.directory='*' -C "$LIBS" checkout -q "$LIBS_REV"
    fi
    # Правки накладываются заново, только когда сменились (mtime — кеш cargo).
    SUM=$(cat /work/ports/craft/libs/* | sha256sum | cut -c1-16)
    if [ "$(cat "$LIBS/.git/fossai-stamp" 2>/dev/null)" != "$SUM" ]; then
        (cd "$LIBS" && git -c safe.directory='*' reset -q --hard && . /work/ports/craft/libs/patch.sh)
        echo "$SUM" > "$LIBS/.git/fossai-stamp"
    fi
    echo '[patch."https://github.com/storytold/craft-libs"]' >> /tmp/patches.toml
    for f in "$LIBS"/crates/*/Cargo.toml; do
        n=$(sed -n 's/^name = "\(.*\)"/\1/p' "$f" | head -1)
        [ -n "$n" ] && echo "$n = { path = \"${f%/Cargo.toml}\" }" >> /tmp/patches.toml
    done
fi

# Переводы интерфейса (craft-i18n тех же авторов, MIT OR Apache-2.0): ревизия
# названа в исходнике программы; без CRAFT_I18N_DIR сборка была бы «English only».
if [ -f craft-i18n.rev ]; then
    I18N_REV=$(tr -d ' \r\n' < craft-i18n.rev)
    I18N=/cache/src/craft-i18n-$I18N_REV
    if [ ! -d "$I18N/locales" ]; then
        rm -rf "$I18N"
        git clone -q --no-checkout https://github.com/storytold/craft-i18n.git "$I18N"
        git -c safe.directory='*' -C "$I18N" checkout -q "$I18N_REV"
    fi
    export CRAFT_I18N_DIR="$I18N" CRAFT_I18N_REQUIRED=1
    echo "build-craft: переводы craft-i18n $I18N_REV"
fi

# Свои git-зависимости приложений (форк egui storytold) — та же подмена и
# для их источника: config-[patch] на crates-io не достаёт до
# [patch."https://github.com/storytold/egui.git"], поэтому eframe из форка
# заменяется в самом Cargo.toml (patch.sh приложения / общий шаг ниже).
sed -i "s#^eframe = { git = \"https://github.com/storytold/egui.git\"[^}]*}#eframe = { path = \"$H/eframe\" }#" Cargo.toml
sed -i "s#^winit = { git = \"https://github.com/storytold/winit.git\"[^}]*}#winit = { path = \"$H/winit\" }#" Cargo.toml

# Размер (23.12): общий набор окон авторов (craft-ui) - дженерики, и с
# opt-level 3 одних его копий выходило 46 МБ из 123 МБ кода WordCraft. Поэтому
# код программ - по размеру, а то, что считает точки, буквы и картинки, -
# по-прежнему на скорость.
cat >> /tmp/patches.toml <<EOF
[profile.release]
opt-level = "s"
codegen-units = 4
EOF
for c in egui-software-backend epaint emath ecolor egui harfrust skrifa read-fonts zeno swash \
    image png zune-jpeg zune-core miniz_oxide flate2 zlib-rs fdeflate tiff image-webp resvg tiny-skia tiny-skia-path \
    hayro hayro-interpret hayro-syntax hayro-jbig2 hayro-jpeg2000 vello_cpu vello_common rten rten-simd rten-vecmath rten-tensor \
    hashbrown memchr aho-corasick regex-automata serde_json quick-xml zip crc32fast sha2 ring \
    craft-image-codecs wordcraft-layout wordcraft-render gridcraft-calc pdfcraft-render; do
    printf '[profile.release.package.%s]\nopt-level = 3\n' "$c" >> /tmp/patches.toml
done

# Подмена с версией, отличной от записанной в Cargo.lock (libc 0.2.190,
# rustix 1.1.5, tokio 1.53.2…), cargo молча не применяет («patch was not
# used»): запись переводится на версию подмены `cargo update --precise`
# (без --precise взялась бы новейшая с crates.io, а не наша).
semver_key() { echo "$1" | awk -F. '{ print ($1 == "0") ? "0." $2 : $1 }'; }
# Готовый Cargo.lock для этого набора подмен — из кеша (перебор `cargo
# update` идёт минуты).
LOCKKEY=$(cat /tmp/patches.toml Cargo.lock Cargo.toml | sha256sum | cut -c1-16)
LOCKED=/cache/locks/$APP-$LOCKKEY.lock
if [ -f "$LOCKED" ]; then
    cp -f "$LOCKED" Cargo.lock
    echo "build-craft: Cargo.lock из кеша ($LOCKKEY)"
else
grep -o '^[a-z0-9_-]* = { path = "[^"]*"\( *, *package = "[^"]*"\)\?' /tmp/patches.toml | while read -r line; do
    dir=$(echo "$line" | sed 's/.*path = "\([^"]*\)".*/\1/')
    name=$(echo "$line" | sed -n 's/.*package = "\([^"]*\)".*/\1/p')
    [ -n "$name" ] || name=${line%% *}
    want=$(sed -n 's/^version = "\([^"]*\)".*/\1/p' "$dir/Cargo.toml" | head -1)
    for v in $(awk -v n="$name" '$0 == "name = \"" n "\"" { getline; gsub(/version = |"/, ""); print }' Cargo.lock); do
        [ "$v" = "$want" ] && continue
        # Только в пределах совместимых по semver (0.2.x ↔ 0.2.y, 1.x ↔ 1.y).
        [ "$(semver_key "$v")" = "$(semver_key "$want")" ] || continue
        cargo update -q --config /tmp/patches.toml -p "$name@$v" --precise "$want" 2>/dev/null \
            && echo "build-craft: $name $v -> $want (подмена FreeOS)" || true
    done
done
mkdir -p /cache/locks
cp -f Cargo.lock "$LOCKED"
fi

if [ "$MODE" = check ]; then
    cargo check --keep-going --release -Zbuild-std=std,panic_abort -Zjson-target-spec \
        --target "$FREEOS_TARGET_SPEC" --config /tmp/patches.toml -p "$PKG" --bin "$BIN" 2>&1 | tee /cache/craft-check-$APP-$ARCH.txt
    exit 0
fi
# Набор libc (libfreeos.a) cargo не отслеживает: новее программы - программа
# компонуется заново (23.12: fchmod из libc не доехал до готовых пакетов).
OUT="$CARGO_TARGET_DIR/$TRIPLE/release/$BIN"
if [ -f "$OUT" ] && [ /work/build/toolchain/sysroot/$ARCH/lib/libfreeos.a -nt "$OUT" ]; then
    rm -f "$OUT" "$OUT.d" "$CARGO_TARGET_DIR/$TRIPLE/release/deps/$BIN-"*
    echo "build-craft: libfreeos.a новее, $BIN компонуется заново"
fi
# Код выхода cargo — мимо tee (у dash нет pipefail).
{ freeos_build "$SRC" -p "$PKG" --bin "$BIN"; echo $? > /tmp/craft-rc; } 2>&1 | tee /cache/craft-build-$APP-$ARCH.txt
[ "$(cat /tmp/craft-rc)" = 0 ] || { echo "build-craft: $APP не собрался"; exit 1; }
OUT="$CARGO_TARGET_DIR/$TRIPLE/release/$BIN"
mkdir -p /work/build/linux
# Таблица символов (у WordCraft 0.21 - 70 МБ из 230) в пакете ни к чему.
for s in llvm-strip strip; do command -v $s >/dev/null && $s -s -o "$OUT.stripped" "$OUT" && break; done
[ -s "$OUT.stripped" ] || cp -f "$OUT" "$OUT.stripped"
cp -f "$OUT.stripped" "/work/build/linux/$APP-$ARCH"
rm -f "$OUT.stripped"
echo "$TAG" > "/work/build/linux/$APP-$ARCH.version"
# Для пакета (xtask craft): значок и лицензии/уведомления выпуска.
SHARE=/work/build/linux/craft-$APP
mkdir -p "$SHARE"
for f in LICENSE-MIT LICENSE-APACHE NOTICE ATTRIBUTION.md; do
    [ -f "$SRC/$f" ] && cp -f "$SRC/$f" "$SHARE/$f"
done
FONTS_REV=$(field fonts)
rm -rf "$SHARE/fonts"
if [ -n "$FONTS_REV" ]; then
    FONTS=/cache/src/craft-fonts-$FONTS_REV
    if [ ! -d "$FONTS/fonts/carlito" ]; then
        rm -rf "$FONTS"
        git clone -q --filter=blob:none --no-checkout https://github.com/storytold/craft-fonts.git "$FONTS"
        git -c safe.directory='*' -C "$FONTS" sparse-checkout set fonts/carlito fonts/caladea fonts/liberation-sans fonts/liberation-serif fonts/liberation-mono
        git -c safe.directory='*' -C "$FONTS" checkout -q "$FONTS_REV"
    fi
    mkdir -p "$SHARE/fonts"
    for f in carlito caladea liberation-sans liberation-serif liberation-mono; do cp -r "$FONTS/fonts/$f" "$SHARE/fonts/"; done
fi
# Словарь правописания и переносы языка системы (выпуск language-packs авторов;
# для ru - словарь LibreOffice, BSD, и переносы TeX, LPPL).
PACK=$(field proofing)
rm -rf "$SHARE/packs"
if [ -n "$PACK" ]; then
    url=${PACK%#*}; sha=${PACK#*#}; loc=$(basename "$url" .tar.zst)
    f=/cache/src/$loc-$sha.tar.zst
    [ -f "$f" ] || curl -sSfL -o "$f" "$url"
    echo "$sha  $f" | sha256sum -c - >/dev/null || { rm -f "$f"; echo "build-craft: SHA-256 словаря $loc не тот"; exit 1; }
    command -v zstd >/dev/null || { apt-get update -q && apt-get install -y -q zstd; } >/dev/null 2>&1
    mkdir -p "$SHARE/packs/$loc"
    zstd -dc "$f" | tar -x -C "$SHARE/packs/$loc"
    [ -f "$SHARE/packs/$loc/pack.toml" ] || { echo "build-craft: в словаре $loc нет pack.toml"; exit 1; }
fi
ICON=$(field icon)
[ -n "$ICON" ] && [ -f "$SRC/$ICON" ] && cp -f "$SRC/$ICON" "$SHARE/icon.png"
ls -la "/work/build/linux/$APP-$ARCH"
