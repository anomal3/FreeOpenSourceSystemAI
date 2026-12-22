#!/bin/sh
# ICU4C для родного CoreCLR (путь 2, 22.12): статические libicuuc.a и
# libicui18n.a под libc FossAi - на них System.Globalization.Native
# (культуры, сравнение строк, календари, IDN, нормализация) вместо
# инвариантной глобализации. Собирается в контейнере fossai-coreclr-builder,
# исходники и итог - в томе /src (на E: только данные для пакета):
#
#   sh /work/ports/dotnet-native/icu.sh      # -> /src/icu/out/{include,lib}, /work/build/dotnet-native/icu/icudt72l.dat
#
# Выпуск - 72.1, тот же, что у пути 1 (libicu72 Debian 12): ответы культур
# совпадают. Архивы сверяются по SHA-512 из SHASUM512.txt выпуска
# (github.com/unicode-org/icu/releases/tag/release-72-1), закреплённым здесь.
#
# Данные (icudt72l.dat, ~31 МиБ) не вкомпонованы: ICU собран с
# --with-data-packaging=archive, файл данных - отдельный необязательный пакет
# dotnet-icu (без него - инвариантная глобализация, принцип малых машин);
# хост отображает его (mmap только для чтения, страницы - по касанию).
#
# ICU не знает FossAi: платформа задана явно (U_PLATFORM=U_PF_LINUX, у
# fossai-clang снят __linux__), без загрузки модулей (--disable-dyload), имена
# без суффикса версии (--disable-renaming: System.Globalization.Native зовёт
# ICU с U_DISABLE_RENAMING, как у мобильных сборок со статическим ICU).
set -e
export DOTNET_NATIVE_DIR=/work/ports/dotnet-native
. $DOTNET_NATIVE_DIR/env.sh
V=72_1
SRC_SHA512=848c341b37c0ff077e34a95d92c6200d5aaddd0ee5e06134101a74e04deb08256a5e817c8aefab020986abe810b7827dd7b2169a60dacd250c298870518dcae8
DAT_SHA512=cc9a8cf2a89dacde4fab4a68ca7a7ba1fd106b71ebc23318fb9293ab96001be825bf89b1daf3da02958ba201ca4f714a67a26db3a51dc03653b9970ebdd5ff56
D=/src/icu
OUT=$D/out
DATA_OUT=/work/build/dotnet-native/icu
BASE=https://github.com/unicode-org/icu/releases/download/release-72-1
mkdir -p $D
cd $D
[ -f SHASUM512.txt ] || curl -fL --retry 5 -o SHASUM512.txt $BASE/SHASUM512.txt
for f in icu4c-$V-src.tgz icu4c-$V-data-bin-l.zip; do
    [ -f $f ] || curl -fL --retry 5 -o $f $BASE/$f
    # Сверка с файлом сумм выпуска; ниже - с закреплёнными здесь.
    grep "  $f\$" SHASUM512.txt | sha512sum -c -
done
got_src=$(sha512sum icu4c-$V-src.tgz | cut -d' ' -f1)
got_dat=$(sha512sum icu4c-$V-data-bin-l.zip | cut -d' ' -f1)
if [ "$got_src" != "$SRC_SHA512" ] || [ "$got_dat" != "$DAT_SHA512" ]; then
    echo "icu: суммы не совпали с закреплёнными:" >&2
    echo "  SRC_SHA512=$got_src" >&2
    echo "  DAT_SHA512=$got_dat" >&2
    exit 1
fi
if [ ! -f icu/.fossai-unpacked ]; then
    rm -rf icu
    tar -xzf icu4c-$V-src.tgz
    touch icu/.fossai-unpacked
fi
# 1. ICU для хоста сборки: его инструменты (icupkg, genrb...) нужны
#    кросс-сборке (--with-cross-build).
if [ ! -f $D/host/.done ]; then
    rm -rf $D/host && mkdir -p $D/host && cd $D/host
    CC=clang CXX=clang++ $D/icu/source/runConfigureICU Linux --disable-tests --disable-samples --disable-extras >/dev/null
    make -j$(nproc) >/dev/null
    touch $D/host/.done
fi
# 2. ICU под libc FossAi: только библиотеки, статически.
if [ ! -f $D/target/.done ] || [ ! -f $D/target/.norenaming ]; then
    rm -rf $D/target && mkdir -p $D/target && cd $D/target
    CC=$DOTNET_NATIVE_DIR/bin/fossai-clang CXX=$DOTNET_NATIVE_DIR/bin/fossai-clang++ \
    AR=llvm-ar RANLIB=llvm-ranlib \
    CPPFLAGS="-DU_PLATFORM=4000 -DU_HAVE_MMAP=1 -DU_TIMEZONE=timezone -DU_HAVE_POPEN=0" \
    CFLAGS="-O2 -w" CXXFLAGS="-O2 -w -std=c++17" \
    $D/icu/source/configure --host=x86_64-pc-linux-musl --build=x86_64-pc-linux-gnu \
        --prefix=$OUT --enable-static --disable-shared --disable-dyload \
        --disable-tools --disable-tests --disable-samples --disable-extras \
        --disable-icuio --disable-layoutex --disable-renaming \
        --with-data-packaging=archive --with-cross-build=$D/host >/dev/null
    make -j$(nproc) >/dev/null
    make install >/dev/null
    touch $D/target/.done $D/target/.norenaming
fi
# 3. Данные - файл для пакета dotnet-icu.
mkdir -p $DATA_OUT
if [ ! -f $DATA_OUT/icudt72l.dat ]; then
    rm -rf $D/data && mkdir -p $D/data
    (cd $D/data && unzip -q -o $D/icu4c-$V-data-bin-l.zip)
    cp $D/data/icudt72l.dat $DATA_OUT/icudt72l.dat
fi
ls -la $OUT/lib $DATA_OUT
