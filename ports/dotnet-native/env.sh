#!/bin/sh
# Окружение контейнера fossai-coreclr-builder: freeos-cc и sysroot (как у Servo).
. /work/ports/servo/builder/freeos-env.sh x86_64 >/dev/null
. /work/ports/dotnet-native/version.sh
export DOTNET_VERSION DOTNET_TAG DOTNET_SHA
export SYSROOT=$FREEOS_SYSROOT/x86_64
