#!/bin/sh
# Родной CoreCLR для FossAi (путь 2): сборка в контейнере fossai-coreclr-builder.
#
#   sh /work/ports/dotnet-native/build.sh [configure|build|host|all]
#
# `all` сначала собирает OpenSSL (openssl.sh, в томе /src/openssl), ICU
# (icu.sh, /src/icu) и SQLite (sqlite.sh, /src/sqlite).
#
# Исходники — /src/runtime (fetch.sh), сборка — /src/build (том fossai-coreclr),
# итог — /work/build/dotnet-native (на E: только он).
set -e
export DOTNET_NATIVE_DIR=/work/ports/dotnet-native
. $DOTNET_NATIVE_DIR/env.sh
R=/src/runtime
B=/src/build/coreclr
OUT=/work/build/dotnet-native
step=${1:-all}

apply_patches() {
    # Патчи dotnet/runtime: ports/dotnet-native/patches/*.patch по порядку, на
    # чистое дерево (метка /src/runtime/.fossai-patched). Правки, сделанные
    # прямо в дереве, сохраняет `build.sh save-patch` (git diff -> патч).
    [ -f $R/.fossai-patched ] && return 0
    for p in $DOTNET_NATIVE_DIR/patches/*.patch; do
        [ -f "$p" ] || continue
        echo "patch: $(basename $p)"
        git -C $R apply --whitespace=nowarn "$p"
    done
    touch $R/.fossai-patched
}

save_patch() {
    git -C $R add -N . 2>/dev/null || true
    git -C $R diff -- . ':!artifacts' ':!.fossai-patched' > $DOTNET_NATIVE_DIR/patches/0001-fossai.patch
    echo "save-patch: $(wc -l < $DOTNET_NATIVE_DIR/patches/0001-fossai.patch) строк"
}

compat_lib() {
    # libfossai-compat.a: Linux-заглушки порта (compat/src/*.c).
    mkdir -p /src/compat-obj
    objs=""
    for c in $DOTNET_NATIVE_DIR/compat/src/*.c; do
        o=/src/compat-obj/$(basename $c .c).o
        x86_64-freeos-cc -O2 -isystem $DOTNET_NATIVE_DIR/compat/include -include $DOTNET_NATIVE_DIR/compat/include/fossai-coreclr.h -c $c -o $o
        objs="$objs $o"
    done
    rm -f /src/compat-lib/libfossai-compat.a
    llvm-ar rcs /src/compat-lib/libfossai-compat.a $objs
}

configure() {
    apply_patches
    # Файлы версии (их обычно пишет msbuild): то же, что build-commons.sh.
    mkdir -p $R/artifacts/obj
    bash $R/eng/native/version/copy_version_files.sh >/dev/null
    mkdir -p $B /src/compat-lib
    for l in rt dl atomic gcc_s pthread_np stdc++; do
        [ -f /src/compat-lib/lib$l.a ] || llvm-ar rc /src/compat-lib/lib$l.a
    done
    compat_lib
    # OpenSSL порта (openssl.sh): есть - собирается и System.Security.Cryptography.Native.
    ssl=""
    if [ -f /src/openssl/out/lib/libssl.a ]; then
        ssl="-DOPENSSL_INCLUDE_DIR=/src/openssl/out/include -DOPENSSL_SSL_LIBRARY=/src/openssl/out/lib/libssl.a -DOPENSSL_CRYPTO_LIBRARY=/src/openssl/out/lib/libcrypto.a -DOPENSSL_USE_STATIC_LIBS=TRUE"
    fi
    # ICU порта (icu.sh): есть - System.Globalization.Native со статическим ICU.
    icu=""
    if [ -f /src/icu/out/lib/libicuuc.a ]; then
        icu="-DCMAKE_ICU_DIR=/src/icu/out"
    fi
    # SQLite порта (sqlite.sh): e_sqlite3 в программе.
    sqlite=""
    if [ -f /src/sqlite/libe_sqlite3.a ]; then
        sqlite="-DFOSSAI_SQLITE_LIB=/src/sqlite/libe_sqlite3.a"
    fi
    cmake -S $R/src/coreclr -B $B -G Ninja $ssl $icu $sqlite \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_TOOLCHAIN_FILE=$DOTNET_NATIVE_DIR/cmake/freeos-linux.cmake \
        -C $DOTNET_NATIVE_DIR/cmake/tryrun-freeos.cmake \
        -DCLR_CMAKE_TARGET_OS=linux -DCLR_CMAKE_TARGET_ARCH=x64 -DCLR_CMAKE_HOST_ARCH=x64 \
        -DCLR_CMAKE_TARGET_FOSSAI=1 -DCLR_CMAKE_TARGET_LINUX_MUSL=1 -DCLR_CMAKE_HOST_LINUX_MUSL=1 \
        -DCLR_CMAKE_WARNINGS_ARE_ERRORS=OFF \
        -DCLR_CMAKE_PGO_INSTRUMENT=0 -DCLR_CMAKE_PGO_OPTIMIZE=0 \
        -DCLR_CMAKE_KEEP_NATIVE_SYMBOLS=true \
        -DFEATURE_EVENT_TRACE=0 -DFEATURE_PERFTRACING=0 -DFEATURE_DBGIPC=0 -DFEATURE_EVENTSOURCE_XPLAT=0 \
        -DFEATURE_SINGLE_FILE_DIAGNOSTICS=0 -DFEATURE_STANDALONE_GC=0 \
        -DFEATURE_DISTRO_AGNOSTIC_SSL=0 -DCLR_CMAKE_USE_SYSTEM_LIBUNWIND=0 \
        -DCLI_CMAKE_FALLBACK_OS=linux \
        "$@"
}

build() {
    ninja -C $B -k 0 ${TARGETS:-fossai-dotnet}
}

stage() {
    # Раскладка компонента в /work/build/dotnet-native/root (как /opt/dotnet-native):
    # dotnet + shared/Microsoft.NETCore.App/<версия>/*.dll из пакета Microsoft.
    pack=/src/pack/microsoft.netcore.app.runtime.linux-x64.$DOTNET_VERSION/runtimes/linux-x64
    fw=$OUT/root/shared/Microsoft.NETCore.App/$DOTNET_VERSION
    rm -rf $OUT/root && mkdir -p $fw
    llvm-strip -o $OUT/root/dotnet $B/fossai-host/dotnet
    cp $pack/lib/net10.0/*.dll $fw/
    cp $pack/lib/net10.0/Microsoft.NETCore.App.deps.json $pack/lib/net10.0/Microsoft.NETCore.App.runtimeconfig.json $fw/ 2>/dev/null || true
    # Каркас ASP.NET Core (Kestrel) - те же сборки, что у пути 1.
    asp=/src/pack/microsoft.aspnetcore.app.runtime.linux-x64.$DOTNET_VERSION/runtimes/linux-x64/lib/net10.0
    if [ -d $asp ]; then
        aspfw=$OUT/root/shared/Microsoft.AspNetCore.App/$DOTNET_VERSION
        mkdir -p $aspfw
        cp $asp/*.dll $aspfw/
    fi
    # Корни TLS (Mozilla, assets/ca/cacert.pem - те же, что ядро отдаёт
    # программам Linux); свои корни машины хост добавляет из /etc/ca.pem.
    mkdir -p $OUT/root/ssl
    cp /work/assets/ca/cacert.pem $OUT/root/ssl/cert.pem
    echo "stage: $(du -sh $OUT/root | cut -f1), dotnet $(stat -c %s $OUT/root/dotnet) байт"
}

case $step in
    configure) shift; configure "$@" ;;
    build) build ;;
    save-patch) save_patch ;;
    stage) stage ;;
    all) sh $DOTNET_NATIVE_DIR/openssl.sh; sh $DOTNET_NATIVE_DIR/icu.sh; sh $DOTNET_NATIVE_DIR/sqlite.sh; configure; build; stage ;;
esac
