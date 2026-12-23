@echo off
chcp 65001 >nul
setlocal EnableDelayedExpansion
rem FossAi release in one script: build, check, publish.
rem
rem   tools\release\release.cmd build     - release ISO + update repo (index, drivers) + build\repo\tools (programs)
rem   tools\release\release.cmd test      - ISO scenarios on the built image (SCEN overrides the list)
rem   tools\release\release.cmd tools     - downloadable programs (build\repo\tools): release "tools" on GitHub
rem                                         and tools/ of the mirror; uploads only what changed (SHA-256)
rem   tools\release\release.cmd tools dry - the same, says what would be uploaded, uploads nothing
rem   tools\release\release.cmd publish   - GitHub release (Latest) + mirrors; needs build\release\notes-<ver>.md
rem   tools\release\release.cmd all       - build, test, then stop: publish is always a separate, deliberate step
rem
rem Logs: build\release\log-<step>.txt. Exit code != 0 = stop, nothing half-published.

cd /d "%~dp0..\.."
set "ROOT=%CD%"
set "PATH=%USERPROFILE%\.cargo\bin;%PATH%"
set "REPO=anomal3/FreeOpenSourceSystemAI"
set "LOGS=%ROOT%\build\release"
if not exist "%LOGS%" mkdir "%LOGS%"
set "STEP=%~1"
if "%STEP%"=="" set "STEP=all"

rem --- version: 0.9.<build> from Cargo.toml + build\build-number (same rule as xtask/src/version.rs)
call :version || exit /b 9

if /i "%STEP%"=="build"   goto build
if /i "%STEP%"=="test"    goto test
if /i "%STEP%"=="publish" goto publish
if /i "%STEP%"=="tools"   goto tools
if /i "%STEP%"=="all"     goto build
echo unknown step "%STEP%" (build ^| test ^| tools [dry] ^| publish ^| all)
exit /b 9

rem ===================================================================
:build
rem The image must be built from committed code only: agents keep work in the shared tree.
set "DIRTY="
for /f "delims=" %%L in ('git status --porcelain --untracked-files^=no ^| findstr /v /c:"Cargo.lock"') do set "DIRTY=1"
if defined DIRTY (
  echo STOP: tracked files differ from HEAD - commit or wait for the agents:
  git status --short --untracked-files=no
  exit /b 1
)
git fetch -q origin
for /f %%H in ('git rev-parse HEAD') do set "HEAD_SHA=%%H"
for /f %%H in ('git rev-parse origin/main') do set "ORIGIN_SHA=%%H"
if not "%HEAD_SHA%"=="%ORIGIN_SHA%" (
  echo STOP: HEAD %HEAD_SHA% is not origin/main %ORIGIN_SHA% - push or pull first
  exit /b 1
)
echo === build from %HEAD_SHA% %DATE% %TIME%
cargo build -q -p xtask || exit /b 2
call :release_env
set "FOSSAI_TARGET_DISK="
set "FOSSAI_TEST_DIR="
echo --- release-iso
target\debug\xtask.exe release-iso -r -a x86_64 > "%LOGS%\log-release-iso.txt" 2>&1 || (echo RELEASE-ISO FAILED, see %LOGS%\log-release-iso.txt & exit /b 2)
call :version || exit /b 9
echo --- repo !VER! (index, drivers, components)
if exist build\repo rmdir /s /q build\repo
target\debug\xtask.exe repo -r -a x86_64 > "%LOGS%\log-repo.txt" 2>&1 || (echo REPO FAILED, see %LOGS%\log-repo.txt & exit /b 3)
powershell -NoProfile -Command "if (Select-String -Path '%LOGS%\log-repo.txt' -Encoding UTF8 -Pattern 'пропущен - нет') { exit 1 }" || (echo STOP: a component package is missing - see log-repo.txt, build it with cargo xtask thirdparty --only ... & exit /b 3)
call :check_files || exit /b 4
echo %HEAD_SHA%> "%LOGS%\source-!VER!.txt"
echo === build OK !VER! %DATE% %TIME%
if /i not "%STEP%"=="all" exit /b 0

rem ===================================================================
:test
call :version || exit /b 9
if not exist "build\release\FossAi_!VER!_x86_64_release.iso" (echo no ISO for !VER! - run build first & exit /b 5)
if "%SCEN%"=="" set "SCEN=iso-choice,iso-usb,iso-ventoy,iso-install,components-online,components-nonet,update-resume"
rem The pair iso-installer-cd + iso-installed-pkgs (same disk) runs as two separate
rem calls: xtask sorts the scenarios of one call and iso-installed-pkgs went first.
if "%CHAIN%"=="" set "CHAIN=iso-installer-cd iso-installed-pkgs"
rem The same package set as the build: without it the harness rebuilt build\ISO with
rem no Node.js/ldhost-wifi and with Chromium, and tested an image nobody publishes.
call :release_env
set "FOSSAI_HEAVY_ONLINE=1"
set "FOSSAI_TARGET_DISK=build\release-target.img"
set "FOSSAI_TEST_DIR=build\release-test"
echo === ISO scenarios !VER!: %SCEN%, then %CHAIN%
cargo build -q -p xtask || exit /b 5
if exist build\release-target.img del build\release-target.img
set "RC=0"
if not "%SCEN%"=="-" (
  target\debug\xtask.exe test -r -a x86_64 -j 1 -s %SCEN% --results "%LOGS%\iso-!VER!.tsv" > "%LOGS%\log-test.txt" 2>&1
  if errorlevel 1 set "RC=1"
  type "%LOGS%\iso-!VER!.tsv"
)
if exist build\release-target.img del build\release-target.img
for %%S in (%CHAIN%) do (
  echo --- %%S
  target\debug\xtask.exe test -r -a x86_64 -j 1 -s %%S --results "%LOGS%\iso-!VER!-%%S.tsv" > "%LOGS%\log-test-%%S.txt" 2>&1
  if errorlevel 1 set "RC=1"
  type "%LOGS%\iso-!VER!-%%S.tsv"
)
if exist build\release-target.img del build\release-target.img
if not "%RC%"=="0" (echo TESTS FAILED - do not publish, see %LOGS%\log-test*.txt & exit /b 5)
echo tested> "%LOGS%\tested-!VER!.txt"
echo === tests OK !VER!. Next: write %LOGS%\notes-!VER!.md and run "release.cmd publish"
exit /b 0

rem ===================================================================
rem Proton, Chromium, .NET, OBSOS, ... live in a release of their own (tag "tools", 23.12): a system
rem release does not upload two gigabytes again, and a program may be updated without a system release.
:tools
if /i "%~2"=="dry" (
  powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools.ps1" -Dry
  if errorlevel 10 exit /b 0
  if errorlevel 1 exit /b 1
  exit /b 0
)
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools.ps1" || exit /b 1
exit /b 0

rem ===================================================================
:publish
set "ISO=build\release\FossAi_%VER%_x86_64_release.iso"
if not exist "%ISO%" (echo no %ISO% & exit /b 6)
if not exist "%LOGS%\tested-%VER%.txt" (echo STOP: %VER% was not tested - run "release.cmd test" & exit /b 6)
if not exist "%LOGS%\notes-%VER%.md" (echo STOP: write release notes %LOGS%\notes-%VER%.md & exit /b 6)
set /p SRC=<"%LOGS%\source-%VER%.txt"
call :check_files || exit /b 6
rem The catalogue "components" goes out with the system too (machines before 23.12 read it there),
rem so the programs it names must be up already.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0tools.ps1" -Dry
if errorlevel 1 (echo STOP: downloadable programs are not uploaded yet - run "release.cmd tools" first & exit /b 6)
rem GitHub keeps assets under 2 GiB.
for %%F in ("%ISO%" build\repo\*.fpk) do if %%~zF GEQ 2147483648 (echo STOP: %%F is over 2 GiB & exit /b 6)

echo === SHA256SUMS
set "SUMS=%LOGS%\SHA256SUMS-%VER%.txt"
powershell -NoProfile -Command "$f = @(Get-Item '%ISO%') + @(Get-ChildItem build\repo -File); ($f | ForEach-Object { (Get-FileHash $_.FullName -Algorithm SHA256).Hash.ToLower() + '  ' + $_.Name }) | Set-Content -Encoding ascii '%SUMS%'" || exit /b 6

echo === 1. GitHub release v%VER% (Latest)
set "ASSETS="%ISO%" "%SUMS%""
for %%F in (build\repo\*) do set "ASSETS=!ASSETS! "%%F""
gh release create v%VER% --repo %REPO% --latest --target %SRC% --title "FossAi %VER%" --notes-file "%LOGS%\notes-%VER%.md" %ASSETS% || (echo GITHUB FAILED & exit /b 7)

echo === 2. Mirror update.fossai.blueboxproduction.ru
call tools\update-server\publish.cmd || (echo MIRROR FAILED - GitHub is already published, rerun publish.cmd & exit /b 8)

echo === 3. Old mirror game.* (index/drivers only: machines on 0.9.1251 ask it first)
ssh -o BatchMode=yes root@game.blueboxproduction.ru "mkdir -p /var/www/freeos-incoming && rm -rf /var/www/freeos-incoming/*"
for %%F in (build\repo\*.fpk build\repo\index build\repo\index.sig build\repo\drivers build\repo\drivers.sig) do scp -q -o BatchMode=yes "%%F" root@game.blueboxproduction.ru:/var/www/freeos-incoming/
ssh -o BatchMode=yes root@game.blueboxproduction.ru "FREEOS_LIVE=/var/www/html/freeos bash -s" < tools\update-server\publish-swap.sh

echo === check
curl.exe -sL https://github.com/%REPO%/releases/latest/download/index | findstr version
curl.exe -sL https://github.com/%REPO%/releases/latest/download/components | findstr /c:"name="
curl.exe -s https://update.fossai.blueboxproduction.ru/freeos/index | findstr version
curl.exe -s https://game.blueboxproduction.ru/freeos/index | findstr version
echo === published %VER%
exit /b 0

rem ===================================================================
rem Package set of the release: build and test must see the same one.
:release_env
set "FOSSAI_WITH_PROTON=1"
set "FOSSAI_WITH_OBS=1"
set "FOSSAI_WITH_VLC=1"
set "FOSSAI_WITH_CHROMIUM=1"
set "FOSSAI_WITH_NODE=1"
set "FOSSAI_LIVE_APPS=0"
set "FOSSAI_LDHOST_WIFI_PACKAGE=1"
set "FOSSAI_LDHOST_WIFI="
set "FOSSAI_WITH_TMNF="
set "FOSSAI_ISO_BIGTEST="
set "FOSSAI_ISO_EMBED_HEAVY="
set "FOSSAI_OBSOS_DIR="
exit /b 0

rem ===================================================================
:version
set "VER="
for /f %%V in ('powershell -NoProfile -File "%~dp0version.ps1"') do set "VER=%%V"
if "%VER%"=="" (echo cannot read the version ^(Cargo.toml + build\build-number^) & exit /b 1)
exit /b 0

:check_files
for %%F in ("build\release\FossAi_%VER%_x86_64_release.iso" build\repo\index build\repo\index.sig build\repo\drivers build\repo\drivers.sig build\repo\components build\repo\components.sig "build\repo\freeos-%VER%-x86_64.fpk") do (
  if not exist %%F (echo STOP: missing %%F & exit /b 1)
)
set "NFZC=0"
for %%F in (build\repo\tools\*.fzc) do set /a NFZC+=1
echo downloadable programs: !NFZC! .fzc in build\repo\tools
for %%I in (proton chromium obs vlc dotnet dotnet-icu dotnet-linux dotnet-sdk ddk ddk-rust broadcom-wl obsos wordcraft gridcraft pdfcraft mailcraft) do (
  call :has_line "id=%%I" build\repo\tools\components || (echo STOP: build\repo\tools\components has no %%I & exit /b 1)
)
rem Every network driver package: installed machines take newer ones from the catalogue (the ISO is
rem checked by release-iso itself, "cargo xtask release-check").
for %%I in (ldhost-net ldhost-net-firmware ldhost-wifi ldhost-wifi-firmware ldhost-storage wifi-iwlwifi wifi-ath12k) do (
  call :has_line "package=%%I" build\repo\drivers || (echo STOP: build\repo\drivers has no %%I & exit /b 1)
)
exit /b 0

rem Whole line in a file with LF line ends: "findstr /x" finds nothing there (23.12).
:has_line
powershell -NoProfile -Command "if ((Get-Content '%~2') -ccontains '%~1') { exit 0 } else { exit 1 }"
exit /b %errorlevel%
