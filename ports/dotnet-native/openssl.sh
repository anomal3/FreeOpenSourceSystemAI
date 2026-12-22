#!/bin/sh
# OpenSSL для родного CoreCLR (путь 2, 22.12): статические libcrypto.a и
# libssl.a под libc FossAi - на них System.Security.Cryptography.Native.OpenSsl
# (TLS у SslStream/HttpClient, X509, хеши, RSA/ECDSA/AES у
# System.Security.Cryptography на Linux). Собираются в контейнере
# fossai-coreclr-builder, исходники и итог - в томе /src (на E: ничего):
#
#   sh /work/ports/dotnet-native/openssl.sh      # -> /src/openssl/out/{include,lib}
#
# Выпуск - ветка 3.5 LTS, архив проверяется по SHA-256 (тот же, что у
# openssl-3.5.10.tar.gz.sha256 выпуска на GitHub).
set -e
export DOTNET_NATIVE_DIR=/work/ports/dotnet-native
. $DOTNET_NATIVE_DIR/env.sh
V=3.5.10
SHA=809c73022dfbda5dc7c6c6908cb838d59cbbace61c02f4e6b5cbf0b3c456ca03
D=/src/openssl
OUT=$D/out
mkdir -p $D
if [ ! -f $D/openssl-$V/.fossai-unpacked ]; then
    [ -f $D/openssl-$V.tar.gz ] || curl -fL --retry 5 -o $D/openssl-$V.tar.gz \
        https://github.com/openssl/openssl/releases/download/openssl-$V/openssl-$V.tar.gz
    echo "$SHA  $D/openssl-$V.tar.gz" | sha256sum -c -
    rm -rf $D/openssl-$V
    tar -C $D -xzf $D/openssl-$V.tar.gz
    touch $D/openssl-$V/.fossai-unpacked
fi
cd $D/openssl-$V
if [ ! -f Makefile ]; then
    # Без ассемблера (переносимо, позже - asm x86_64), без .so и загрузки
    # модулей (загрузчика у родных программ нет), без движков, async
    # (makecontext), безопасной памяти (mlock/madvise) и программ.
    # Энтропия - getentropy libc (SYS_RANDOM), каталог корней - /etc/ssl
    # (у родного dotnet корни даёт хост: SSL_CERT_FILE).
    CC=$DOTNET_NATIVE_DIR/bin/fossai-clang AR=llvm-ar RANLIB=llvm-ranlib \
    ./Configure linux-x86_64 no-asm no-shared no-dso no-module no-async no-engine \
        no-secure-memory no-afalgeng no-ktls no-tests no-apps no-docs no-uplink \
        --prefix=$OUT --openssldir=/etc/ssl --libdir=lib \
        -DOPENSSL_NO_SECURE_MEMORY
fi
make -j$(nproc) build_libs
make install_dev >/dev/null
ls -la $OUT/lib
