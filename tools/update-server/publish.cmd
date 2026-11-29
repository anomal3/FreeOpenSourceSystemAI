@echo off
rem Publish a FreeOS update repository to the update server.
rem
rem   cargo xtask repo -r            builds and signs build\repo (index, index.sig,
rem                                  freeos-<version>-<arch>.fpk, drivers*)
rem   tools\update-server\publish.cmd [dir]
rem
rem The signing key never leaves the PC (build\keys\, git-ignored): the server
rem only gets signed files. The upload goes to a staging directory outside the
rem web root; publish-swap.sh checks size and sha256 of every image the index
rem names and only then makes the index live (the previous one stays as
rem index.prev). Served as https://game.blueboxproduction.ru/freeos/ (and over
rem http, and on the bare server address for machines with an old /etc/update.cfg).
setlocal
if "%FREEOS_SERVER%"=="" (set "FREEOS_SERVER=root@game.blueboxproduction.ru")
set "HERE=%~dp0"
set "REPO=%~1"
if "%REPO%"=="" (set "REPO=%HERE%..\..\build\repo")
if not exist "%REPO%\index" if not exist "%REPO%\drivers" (
  echo publish: no index or drivers in %REPO% - run cargo xtask repo first
  exit /b 1
)
ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new %FREEOS_SERVER% "mkdir -p /var/www/freeos-incoming && rm -rf /var/www/freeos-incoming/*" || exit /b 1
scp -q -o BatchMode=yes "%REPO%\*" %FREEOS_SERVER%:/var/www/freeos-incoming/ || exit /b 1
ssh -o BatchMode=yes %FREEOS_SERVER% "bash -s" < "%HERE%publish-swap.sh" || exit /b 1
curl.exe -s -o NUL -w "https://game.blueboxproduction.ru/freeos/index: %%{http_code}\n" https://game.blueboxproduction.ru/freeos/index
