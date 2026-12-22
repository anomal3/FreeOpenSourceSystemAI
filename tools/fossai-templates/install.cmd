@echo off
rem FossAi SDK for C#: the .fpk packer, the NuGet package FossAi.Sdk and the project templates
rem (Visual Studio, Rider, dotnet new). ASCII only: cmd misreads UTF-8 batch lines.
setlocal
set "HERE=%~dp0"
set "ROOT=%HERE%..\.."
set "BIN=%USERPROFILE%\.fossai\bin"
set "FEED=%USERPROFILE%\.fossai\nuget"

echo [1/3] Packer cargo-fossai ...
if exist "%USERPROFILE%\.cargo\bin" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
pushd "%ROOT%"
cargo build --release -p cargo-fossai
if errorlevel 1 goto nocargo
popd
if not exist "%BIN%" mkdir "%BIN%"
copy /y "%ROOT%\target\release\cargo-fossai.exe" "%BIN%\cargo-fossai.exe" >nul
echo       %BIN%\cargo-fossai.exe

echo [2/3] NuGet package FossAi.Sdk ...
if not exist "%FEED%" mkdir "%FEED%"
dotnet pack "%ROOT%\tools\fossai-sdk-dotnet\FossAi.Sdk\FossAi.Sdk.csproj" -c Release -o "%FEED%" --nologo -v q
if errorlevel 1 goto nodotnet
rem Drop the cached copy so a rebuilt package of the same version is taken.
if exist "%USERPROFILE%\.nuget\packages\fossai.sdk" rmdir /s /q "%USERPROFILE%\.nuget\packages\fossai.sdk"
rem Avalonia.FossAi: the FossAi platform of Avalonia (template fossai-avalonia).
dotnet pack "%ROOT%\tools\fossai-sdk-dotnet\Avalonia.FossAi\Avalonia.FossAi.csproj" -c Release -o "%FEED%" --nologo -v q
if errorlevel 1 goto nodotnet
if exist "%USERPROFILE%\.nuget\packages\avalonia.fossai" rmdir /s /q "%USERPROFILE%\.nuget\packages\avalonia.fossai"
rem The source may already exist: that is not an error.
dotnet nuget add source "%FEED%" -n FossAi >nul 2>&1
if errorlevel 1 (echo       source FossAi is already registered) else (echo       source FossAi registered)
echo       %FEED%

echo [3/3] Project templates ...
dotnet new install "%HERE%content\winforms" --force
if errorlevel 1 goto nodotnet
dotnet new install "%HERE%content\console" --force
if errorlevel 1 goto nodotnet
dotnet new install "%HERE%content\avalonia" --force
if errorlevel 1 goto nodotnet
dotnet new install "%HERE%content\web" --force
if errorlevel 1 goto nodotnet

echo.
echo Done. Visual Studio / Rider: New Project - "FossAi".
echo Command line: dotnet new fossai-winforms -n MyApp, then dotnet build in MyApp.
echo The build puts MyApp.fpk next to MyApp.dll; FossAi.Sdk comes from %FEED%.
exit /b 0

:nocargo
popd
echo Cannot build cargo-fossai: Rust (rustup) and the FossAi tree are needed.
exit /b 1

:nodotnet
echo Cannot build or install: .NET SDK 10 or newer is needed.
exit /b 1
