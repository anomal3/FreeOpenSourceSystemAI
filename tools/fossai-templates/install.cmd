@echo off
rem FossAi SDK for C#: the .fpk packer and the project templates
rem (Visual Studio, Rider, dotnet new). ASCII only: cmd misreads UTF-8 batch lines.
setlocal
set "HERE=%~dp0"
set "ROOT=%HERE%..\.."
set "BIN=%USERPROFILE%\.fossai\bin"

echo [1/2] Packer cargo-fossai ...
if exist "%USERPROFILE%\.cargo\bin" set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
pushd "%ROOT%"
cargo build --release -p cargo-fossai
if errorlevel 1 goto nocargo
popd
if not exist "%BIN%" mkdir "%BIN%"
copy /y "%ROOT%\target\release\cargo-fossai.exe" "%BIN%\cargo-fossai.exe" >nul
echo       %BIN%\cargo-fossai.exe

echo [2/2] Project templates ...
dotnet new install "%HERE%content\winforms" --force
if errorlevel 1 goto nodotnet
dotnet new install "%HERE%content\console" --force
if errorlevel 1 goto nodotnet

echo.
echo Done. Visual Studio / Rider: New Project - "FossAi".
echo Command line: dotnet new fossai-winforms -n MyApp, then dotnet build in MyApp.
echo The build puts MyApp.fpk next to MyApp.dll.
exit /b 0

:nocargo
popd
echo Cannot build cargo-fossai: Rust (rustup) and the FossAi tree are needed.
exit /b 1

:nodotnet
echo Cannot install the templates: .NET SDK 10 or newer is needed.
exit /b 1
