# Хост сборки родного CoreCLR (путь 2, docs/DOTNET_NATIVE_PLAN.md).
# Поверх fossai-builder (clang/lld 22, Rust, freeos-cc) — cmake и ninja,
# которых требует сборка dotnet/runtime.
#
#   docker build -t fossai-coreclr-builder ports/dotnet-native/builder
#   docker run --rm -v <проект>:/work -v fossai-coreclr:/src fossai-coreclr-builder \
#       sh /work/ports/dotnet-native/build.sh
#
# Исходники и сборка лежат в томе `fossai-coreclr` (/src): дерево dotnet/runtime
# и его объектные файлы — десятки гигабайт, на E: им не место.
FROM fossai-builder

RUN apt-get update && apt-get install -y --no-install-recommends \
        cmake ninja-build python3 jq \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /work
