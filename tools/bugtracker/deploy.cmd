@echo off
rem Deploy the FreeOS bug tracker and the nginx prefixes /freeos/ and /bugs/
rem to the server behind game.blueboxproduction.ru. Run from anywhere on the PC
rem (the SSH key of the PC opens the server). See tools\bugtracker\install.sh.
setlocal
if "%FREEOS_SERVER%"=="" (set "FREEOS_SERVER=root@game.blueboxproduction.ru")
set "HERE=%~dp0"
ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new %FREEOS_SERVER% "rm -rf /root/freeos-bugs-incoming/demo && mkdir -p /root/freeos-bugs-incoming" || exit /b 1
scp -q -o BatchMode=yes "%HERE%server.py" "%HERE%freeos-bugs.service" "%HERE%nginx-freeos-https.conf" "%HERE%nginx-freeos-http.conf" "%HERE%install.sh" %FREEOS_SERVER%:/root/freeos-bugs-incoming/ || exit /b 1
if exist "%HERE%demo\*.json" scp -q -r -o BatchMode=yes "%HERE%demo" %FREEOS_SERVER%:/root/freeos-bugs-incoming/ || exit /b 1
ssh -o BatchMode=yes %FREEOS_SERVER% "sed -i 's/\r$//' /root/freeos-bugs-incoming/install.sh && bash /root/freeos-bugs-incoming/install.sh" || exit /b 1
echo bug tracker: https://game.blueboxproduction.ru/bugs/
