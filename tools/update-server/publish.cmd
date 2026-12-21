@echo off
rem Publish a FreeOS update repository to the update server.
rem
rem   cargo xtask repo -r            builds and signs build\repo (index, index.sig,
rem                                  freeos-<version>-<arch>.fpk, drivers*,
rem                                  components, components.sig and the packed
rem                                  network components *.fzc - 21.12)
rem   set FREEOS_SKIP_FZC=1           do not upload *.fzc (they are live already
rem                                  with the same names; publish-swap.sh checks
rem                                  size and sha256 of the live copies)
rem   tools\update-server\publish.cmd [dir]
rem
rem The signing key never leaves the PC (build\keys\, git-ignored): the server
rem only gets signed files. The upload goes to a staging directory outside the
rem web root; publish-swap.sh checks size and sha256 of every image the index
rem names and only then makes the index live (the previous one stays as
rem index.prev). Live directory /var/www/fossai/freeos, served as
rem https://update.fossai.blueboxproduction.ru/freeos/ and over plain http (18.12;
rem the former game.blueboxproduction.ru keeps only the bug tracker).
rem GitHub Releases is the main repository; this server is the spare.
setlocal
if "%FREEOS_SERVER%"=="" (set "FREEOS_SERVER=root@update.fossai.blueboxproduction.ru")
set "HERE=%~dp0"
set "REPO=%~1"
if "%REPO%"=="" (set "REPO=%HERE%..\..\build\repo")
if not exist "%REPO%\index" if not exist "%REPO%\drivers" (
  echo publish: no index or drivers in %REPO% - run cargo xtask repo first
  exit /b 1
)
ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new %FREEOS_SERVER% "mkdir -p /var/www/freeos-incoming && rm -rf /var/www/freeos-incoming/*" || exit /b 1
if "%FREEOS_SKIP_FZC%"=="1" (
  for %%F in ("%REPO%\*") do if /i not "%%~xF"==".fzc" scp -q -o BatchMode=yes "%%~fF" %FREEOS_SERVER%:/var/www/freeos-incoming/ || exit /b 1
) else (
  scp -q -o BatchMode=yes "%REPO%\*" %FREEOS_SERVER%:/var/www/freeos-incoming/ || exit /b 1
)
ssh -o BatchMode=yes %FREEOS_SERVER% "bash -s" < "%HERE%publish-swap.sh" || exit /b 1
curl.exe -s -o NUL -w "https://update.fossai.blueboxproduction.ru/freeos/index: %%{http_code}\n" https://update.fossai.blueboxproduction.ru/freeos/index
