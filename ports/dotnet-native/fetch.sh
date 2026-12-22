#!/bin/sh
# Исходники dotnet/runtime закреплённого тега и пакет среды Microsoft linux-x64
# того же выпуска (управляемые сборки: System.Private.CoreLib и библиотеки) —
# в том /src контейнера fossai-coreclr-builder. Повторный запуск ничего не
# качает заново.
set -e
. /work/ports/dotnet-native/version.sh
mkdir -p /src
if [ ! -d /src/runtime/.git ]; then
    git clone --depth 1 --branch "$DOTNET_TAG" https://github.com/dotnet/runtime /src/runtime
fi
got=$(git -C /src/runtime rev-parse HEAD)
if [ "$got" != "$DOTNET_SHA" ]; then
    echo "fetch: /src/runtime на $got, ждали $DOTNET_SHA ($DOTNET_TAG)" >&2
    exit 1
fi
# Управляемая часть: Microsoft.NETCore.App.Runtime.linux-x64 — та же, что ставит
# путь 1 (слой Linux); её IL не зависит от того, кто исполняет.
pack=/src/pack/microsoft.netcore.app.runtime.linux-x64.$DOTNET_VERSION
if [ ! -f "$pack/.done" ]; then
    mkdir -p "$pack"
    curl -fL --retry 5 -o /src/pack/runtime.nupkg \
        "https://api.nuget.org/v3-flatcontainer/microsoft.netcore.app.runtime.linux-x64/$DOTNET_VERSION/microsoft.netcore.app.runtime.linux-x64.$DOTNET_VERSION.nupkg"
    (cd "$pack" && unzip -q -o /src/pack/runtime.nupkg)
    rm -f /src/pack/runtime.nupkg
    touch "$pack/.done"
fi
# ASP.NET Core (22.12): Microsoft.AspNetCore.App.Runtime.linux-x64 того же
# выпуска - управляемые сборки каркаса Microsoft.AspNetCore.App (Kestrel).
asp=/src/pack/microsoft.aspnetcore.app.runtime.linux-x64.$DOTNET_VERSION
if [ ! -f "$asp/.done" ]; then
    mkdir -p "$asp"
    curl -fL --retry 5 -o /src/pack/aspnet.nupkg \
        "https://api.nuget.org/v3-flatcontainer/microsoft.aspnetcore.app.runtime.linux-x64/$DOTNET_VERSION/microsoft.aspnetcore.app.runtime.linux-x64.$DOTNET_VERSION.nupkg"
    (cd "$asp" && unzip -q -o /src/pack/aspnet.nupkg)
    rm -f /src/pack/aspnet.nupkg
    touch "$asp/.done"
fi
echo "fetch: $DOTNET_TAG $got, пакеты $pack, $asp"
