# Сборка родных clang/lld/llvm-ar/nm/objcopy FossAi (21.12): образ fossai-builder
# (clang 22 хоста, Rust той же ночной сборки, что у проекта) + cmake и ninja.
#
#   docker build -t fossai-llvm-builder ports/llvm
#   docker run --rm -v <проект>:/work -v fossai-llvm:/llvm fossai-llvm-builder \
#       bash /work/ports/llvm/build.sh all
FROM fossai-builder

RUN apt-get update && apt-get install -y --no-install-recommends cmake ninja-build \
    && rm -rf /var/lib/apt/lists/* && cmake --version && ninja --version

WORKDIR /llvm
