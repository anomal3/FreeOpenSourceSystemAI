#!/bin/bash
# Родные clang, ld.lld, llvm-ar, llvm-nm, llvm-objcopy FossAi (x86-64): одна
# программа `llvm` (LLVM_TOOL_LLVM_DRIVER_BUILD, вызов `llvm clang ...`,
# `llvm ld.lld ...`), статическая, на своей libc (picolibc + libfreeos) и
# libc++ из build/toolchain/sysroot. Запускать в fossai-llvm-builder (Dockerfile
# рядом), исходники и сборка - в томе /llvm (на E: места нет), на E: - только
# итог build/llvm-native/.
#
#   bash /work/ports/llvm/build.sh all          всё по порядку
#   bash /work/ports/llvm/build.sh fetch|host|configure|build|stage
#
# Версия - ports/llvm/LLVM_REV (дерево rustc), правки - ports/llvm/patches.
set -euo pipefail
W=/work
V=/llvm
HERE=$W/ports/llvm
. <(grep -E '^(repo|commit|version|sha256)=' $HERE/LLVM_REV)
SRC=$V/src-$commit
JOBS=${JOBS:-$(nproc)}

env_setup() {
    # Обёртка freeos-cc под Linux: имена <арх>-freeos-<инструмент>.
    mkdir -p /opt/freeos/bin /opt/host/bin
    ln -sf "$(command -v clang)" /opt/host/bin/cc
    ln -sf "$(command -v clang++)" /opt/host/bin/c++
    export PATH=/opt/host/bin:$PATH
    if [ ! -x /opt/freeos/bin/freeos-cc ] || [ $W/crates/freeos-cc/src/lib.rs -nt /opt/freeos/bin/freeos-cc ]; then
        CARGO_TARGET_DIR=$V/freeos-cc-target RUSTUP_TOOLCHAIN=nightly-2026-08-11 \
            cargo build -q --release --manifest-path $W/crates/freeos-cc/Cargo.toml --bin freeos-cc
        cp -f $V/freeos-cc-target/release/freeos-cc /opt/freeos/bin/freeos-cc
    fi
    for t in cc c++ ar ranlib nm objcopy strip ld; do
        ln -sf /opt/freeos/bin/freeos-cc /opt/freeos/bin/x86_64-freeos-$t
    done
    # sysroot - копией в том: заголовки libc++ читает каждый из ~3000 файлов.
    # Обновляется только по `build.sh resync` (иначе новые даты заголовков
    # пересобрали бы всё дерево).
    if [ ! -f $V/sysroot/.copied ]; then
        rm -rf $V/sysroot && mkdir -p $V/sysroot/x86_64
        cp -a $W/build/toolchain/sysroot/x86_64/include $W/build/toolchain/sysroot/x86_64/lib $V/sysroot/x86_64/
        touch $V/sysroot/.copied
    fi
    export FREEOS_SYSROOT=$V/sysroot
    export PATH=/usr/lib/llvm-22/bin:$PATH
    # posix_spawn/waitpid (libc/freeos/spawn.c) - и в старый sysroot, пока
    # `cargo xtask sdk` его не пересобрал.
    if [ ! -f $V/spawn.o ] || [ $W/libc/freeos/spawn.c -nt $V/spawn.o ]; then
        /opt/freeos/bin/x86_64-freeos-cc -O2 -I$W/libc/freeos -c $W/libc/freeos/spawn.c -o $V/spawn.o
        llvm-ar rs $V/sysroot/x86_64/lib/libfreeos.a $V/spawn.o
    fi
}

fetch() {
    if [ -f $SRC/.patched ]; then return; fi
    mkdir -p $V/dl
    local tgz=$V/dl/llvm-$commit.tar.gz
    if [ ! -f $tgz ]; then
        curl -fL --retry 5 -o $tgz.part $repo/archive/$commit.tar.gz
        mv $tgz.part $tgz
    fi
    echo "$sha256  $tgz" | sha256sum -c -
    rm -rf $SRC $V/llvm-project-$commit
    tar xzf $tgz -C $V \
        llvm-project-$commit/llvm llvm-project-$commit/clang llvm-project-$commit/lld \
        llvm-project-$commit/cmake llvm-project-$commit/libc llvm-project-$commit/third-party llvm-project-$commit/libunwind/include
    mv $V/llvm-project-$commit $SRC
    # Нетронутое дерево - коммитом: правки потом снимаются `git diff`
    # (`build.sh diff` -> patches/).
    git -C $SRC init -q && git -C $SRC add -A && git -C $SRC -c user.name=b -c user.email=b@b commit -qm pristine
    for p in $HERE/patches/*.patch; do
        [ -f "$p" ] || continue
        echo "patch: $(basename $p)"
        git -C $SRC apply "$p"
    done
    touch $SRC/.patched
}

host() {
    # llvm-tblgen и clang-tblgen для машины сборки.
    cmake -G Ninja -S $SRC/llvm -B $V/host -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
        -DLLVM_ENABLE_PROJECTS=clang -DLLVM_TARGETS_TO_BUILD=X86 \
        -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF \
        -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF >/dev/null
    ninja -C $V/host -j$JOBS llvm-tblgen clang-tblgen llvm-min-tblgen
}

configure() {
    env_setup
    rm -f $V/cross/CMakeCache.txt
    cmake -G Ninja -S $SRC/llvm -B $V/cross \
        -DCMAKE_TOOLCHAIN_FILE=$HERE/fossai-x86_64.cmake \
        -DCMAKE_BUILD_TYPE=Release \
        -DLLVM_ENABLE_PROJECTS="clang;lld" \
        -DLLVM_TARGETS_TO_BUILD=X86 \
        -DLLVM_HOST_TRIPLE=x86_64-unknown-linux-elf \
        -DLLVM_DEFAULT_TARGET_TRIPLE=x86_64-unknown-linux-elf \
        -DLLVM_NATIVE_TOOL_DIR=$V/host/bin \
        -DLLVM_TABLEGEN=$V/host/bin/llvm-tblgen \
        -DCLANG_TABLEGEN=$V/host/bin/clang-tblgen \
        -DLLVM_TOOL_LLVM_DRIVER_BUILD=ON \
        -DLLVM_DISTRIBUTION_COMPONENTS="clang;lld;llvm-ar;llvm-nm;llvm-objcopy;llvm-driver;clang-resource-headers" \
        -DLLVM_ENABLE_THREADS=ON \
        -DLLVM_ENABLE_PIC=OFF \
        -DLLVM_ENABLE_ZLIB=OFF -DLLVM_ENABLE_ZSTD=OFF -DLLVM_ENABLE_LIBXML2=OFF \
        -DLLVM_ENABLE_LIBEDIT=OFF -DLLVM_ENABLE_LIBPFM=OFF -DLLVM_ENABLE_CURL=OFF -DLLVM_ENABLE_HTTPLIB=OFF \
        -DLLVM_ENABLE_TERMINFO=OFF -DLLVM_ENABLE_PLUGINS=OFF -DLLVM_ENABLE_BACKTRACES=OFF \
        -DLLVM_ENABLE_CRASH_OVERRIDES=OFF -DLLVM_ENABLE_UNWIND_TABLES=OFF \
        -DLLVM_INCLUDE_TESTS=OFF -DLLVM_INCLUDE_BENCHMARKS=OFF -DLLVM_INCLUDE_EXAMPLES=OFF \
        -DLLVM_INCLUDE_DOCS=OFF -DLLVM_INCLUDE_UTILS=OFF -DLLVM_BUILD_UTILS=OFF \
        -DCLANG_ENABLE_STATIC_ANALYZER=OFF -DCLANG_PLUGIN_SUPPORT=OFF \
        -DCLANG_ENABLE_OBJC_REWRITER=OFF -DCLANG_INCLUDE_TESTS=OFF -DCLANG_INCLUDE_DOCS=OFF \
        -DCLANG_DEFAULT_LINKER=lld \
        -DLLVM_ENABLE_ASSERTIONS=OFF \
        -DCMAKE_DISABLE_PRECOMPILE_HEADERS=ON -DLLVM_ENABLE_PRECOMPILED_HEADERS=OFF
}

build() {
    env_setup
    ninja -C $V/cross -j$JOBS llvm-driver clang-resource-headers
}

stage() {
    # Итог на E: build/llvm-native/: bin/llvm (без отладки), lib/clang/<N>/include.
    local out=$W/build/llvm-native
    rm -rf $out.new && mkdir -p $out.new/bin $out.new/lib
    /usr/lib/llvm-22/bin/llvm-strip --strip-all -o $out.new/bin/llvm $V/cross/bin/llvm
    cp -r $V/cross/lib/clang $out.new/lib/
    echo "$version $commit" > $out.new/VERSION
    cp $SRC/llvm/LICENSE.TXT $out.new/LICENSE.TXT
    rm -rf $out && mv $out.new $out
    ls -la $out/bin
    du -sh $out
}

case "${1:-all}" in
    fetch) fetch ;;
    host) fetch; host ;;
    configure) configure ;;
    build) build ;;
    stage) stage ;;
    env) env_setup ;;
    resync) rm -f $V/sysroot/.copied; env_setup ;;
    diff) git -C $SRC diff > $HERE/patches/0001-fossai.patch; git -C $SRC diff --stat ;;
    all) fetch; host; configure; build; stage ;;
    *) echo "build.sh fetch|host|configure|build|stage|all"; exit 2 ;;
esac
